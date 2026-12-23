use std::collections::HashMap;
use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema::{
    ContentBlock, ContentChunk, Meta, SessionUpdate, ToolCallContent, ToolCallStatus,
};
use serde_json::Value;

use super::{Item, block_text};

const LAUNCHERS: [&str; 2] = ["Agent", "Task"];

const CODEX_SPAWN: &str = "spawnAgent";

const TITLE_LIMIT: usize = 60;

#[derive(Debug, Clone, PartialEq)]
pub struct Thread {
    pub id: String,
    pub title: String,
    pub kind: Option<String>,
    pub prompt: String,
    pub agent: Option<String>,
    pub status: ToolCallStatus,
    pub background: bool,
    pub codex: bool,
    pub live: bool,
    pub since: Option<Instant>,
    pub took: Option<Duration>,
    pub items: Vec<Item>,
}

impl Thread {
    fn new(id: String) -> Self {
        Self {
            id,
            title: String::new(),
            kind: None,
            prompt: String::new(),
            agent: None,
            status: ToolCallStatus::InProgress,
            background: false,
            codex: false,
            live: false,
            since: None,
            took: None,
            items: Vec::new(),
        }
    }

    pub fn running(&self) -> bool {
        matches!(
            self.status,
            ToolCallStatus::Pending | ToolCallStatus::InProgress
        )
    }

    fn launch(&mut self, input: Option<&Value>, meta: Option<&Meta>, content: Option<String>) {
        let input = input.unwrap_or(&Value::Null);
        if let Some(agent) = content.as_deref().and_then(launched) {
            self.agent = Some(agent.to_owned());
        }
        if let Some(prompt) = input["prompt"].as_str() {
            self.prompt = prompt.to_owned();
        } else if let Some(content) = content.filter(|_| self.prompt.is_empty()) {
            self.prompt = content;
        }
        if let Some(kind) = input["subagent_type"].as_str() {
            self.kind = Some(kind.to_owned());
        }
        if let Some(description) = input["description"].as_str() {
            self.title = description.to_owned();
        }
        if self.codex && self.title.is_empty() {
            self.title = short(&self.prompt);
        }
        self.background |= self.codex || input["run_in_background"].as_bool() == Some(true);

        let response = claude(meta).map_or(&Value::Null, |claude| &claude["toolResponse"]);
        if let Some(agent) = response["agentId"]
            .as_str()
            .or_else(|| input["receiverThreadIds"][0].as_str())
        {
            self.agent = Some(agent.to_owned());
        }
        self.background |= response["status"].as_str() == Some("async_launched");
    }

    fn settle(&mut self, status: ToolCallStatus, at: Option<Instant>) {
        let was = self.running();
        self.status = status;
        let Some(at) = at else {
            return;
        };
        if self.running() && self.since.is_none() {
            self.since = Some(at);
        }
        if was && !self.running() && !self.background {
            self.took = (self.since).map(|since| at.saturating_duration_since(since));
        }
    }

    fn tool(&mut self, id: &str) -> Option<&mut Item> {
        self.items
            .iter_mut()
            .find(|item| matches!(item, Item::Tool { id: known, .. } if known == id))
    }

    fn say(&mut self, chunk: &ContentChunk, thought: bool) {
        let text = block_text(&chunk.content);
        match (self.items.last_mut(), thought) {
            (Some(Item::Agent { text: last, .. }), false) | (Some(Item::Thought(last)), true) => {
                last.push_str(&text);
            }
            (_, false) => self.items.push(Item::Agent { text, live: true }),
            (_, true) => self.items.push(Item::Thought(text)),
        }
    }
}

#[derive(Debug, Default)]
pub struct Threads {
    pub list: Vec<Thread>,
    index: HashMap<String, usize>,
    owner: HashMap<String, usize>,
}

impl Threads {
    pub fn get(&self, id: &str) -> Option<&Thread> {
        self.list.get(*self.index.get(id)?)
    }

    pub fn finish(&mut self, now: Instant) {
        for thread in &mut self.list {
            thread.live = false;
            if thread.running() {
                thread.settle(ToolCallStatus::Completed, Some(now));
            }
        }
    }

    pub fn take(&mut self, update: &SessionUpdate, now: Option<Instant>) -> bool {
        let live = now.is_some();
        match update {
            SessionUpdate::ToolCall(call) => {
                let id = call.tool_call_id.0.to_string();
                let meta = call.meta.as_ref();
                if let Some(at) = self.child(meta, &id) {
                    self.owner.insert(id.clone(), at);
                    let tool = Item::Tool {
                        id: id.clone(),
                        title: call.title.clone(),
                        status: call.status,
                        kind: call.kind,
                        detail: std::sync::Arc::default(),
                    };
                    let thread = &mut self.list[at];
                    thread.live |= live;
                    match thread.tool(&id) {
                        Some(item) => *item = tool,
                        None => thread.items.push(tool),
                    }
                    return true;
                }

                let codex = call.title == CODEX_SPAWN;
                if codex || launcher(meta) {
                    let at = self.thread(&id);
                    let thread = &mut self.list[at];
                    thread.codex = codex;
                    thread.live |= live;
                    if !codex {
                        thread.title.clone_from(&call.title);
                    }
                    thread.launch(call.raw_input.as_ref(), meta, text(&call.content));
                    thread.settle(call.status, now);
                }
                false
            }
            SessionUpdate::ToolCallUpdate(next) => {
                let id = next.tool_call_id.0.to_string();
                let meta = next.meta.as_ref();
                let owner = self
                    .child(meta, &id)
                    .or_else(|| self.owner.get(&id).copied());
                if let Some(at) = owner {
                    self.list[at].live |= live;
                    if let Some(Item::Tool { title, status, .. }) = self.list[at].tool(&id) {
                        if let Some(next_title) = &next.fields.title {
                            title.clone_from(next_title);
                        }
                        if let Some(next_status) = next.fields.status {
                            *status = next_status;
                        }
                    }
                    return true;
                }

                if let Some(&at) = self.index.get(&id) {
                    let thread = &mut self.list[at];
                    thread.live |= live;
                    if let Some(title) = &next.fields.title
                        && !thread.codex
                    {
                        thread.title.clone_from(title);
                    }
                    let content = next.fields.content.as_deref().and_then(text);
                    thread.launch(next.fields.raw_input.as_ref(), meta, content);
                    if let Some(status) = next.fields.status {
                        thread.settle(status, now);
                    }
                }
                false
            }
            SessionUpdate::AgentMessageChunk(chunk) | SessionUpdate::AgentThoughtChunk(chunk) => {
                let Some(at) = self.child(chunk.meta.as_ref(), "") else {
                    return false;
                };
                let thought = matches!(update, SessionUpdate::AgentThoughtChunk(_));
                self.list[at].live |= live;
                self.list[at].say(chunk, thought);
                true
            }
            _ => false,
        }
    }

    fn child(&mut self, meta: Option<&Meta>, own: &str) -> Option<usize> {
        let parent = claude(meta)?["parentToolUseId"].as_str()?;
        if parent == own {
            return None;
        }

        Some(self.thread(parent))
    }

    fn thread(&mut self, id: &str) -> usize {
        if let Some(&at) = self.index.get(id) {
            return at;
        }
        let at = self.list.len();
        self.index.insert(id.to_owned(), at);
        self.list.push(Thread::new(id.to_owned()));

        at
    }
}

fn claude(meta: Option<&Meta>) -> Option<&Value> {
    meta?.get("claudeCode")
}

fn launcher(meta: Option<&Meta>) -> bool {
    claude(meta)
        .and_then(|claude| claude["toolName"].as_str())
        .is_some_and(|name| LAUNCHERS.contains(&name))
}

fn text(content: &[ToolCallContent]) -> Option<String> {
    content.iter().find_map(|item| match item {
        ToolCallContent::Content(content) => match &content.content {
            ContentBlock::Text(text) => Some(text.text.clone()),
            _ => None,
        },
        _ => None,
    })
}

fn launched(result: &str) -> Option<&str> {
    let agent = (result.lines()).find_map(|line| line.strip_prefix("agentId: "))?;

    agent.split_whitespace().next()
}

fn short(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    match line.char_indices().nth(TITLE_LIMIT) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_owned(),
    }
}
