mod tasks;
mod threads;
mod tools;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use acp_room::event::{Down, Event, Participant, text_of};
use agent_client_protocol::v1::schema::{
    ContentBlock, CreateElicitationRequest, ElicitationMode, ElicitationPropertySchema,
    EmbeddedResourceResource, EnumOption, MessageId, MultiSelectItems, PermissionOption,
    RequestPermissionRequest, SessionConfigOption, SessionUpdate, ToolCallStatus, ToolKind,
};
use atrix_client::history::SessionUri;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use gpui_kit::{Image, ImageFormat};

pub use self::tasks::{Task, Tasks};
pub use self::threads::{Thread, Threads};
pub use self::tools::{Detail, Hunk, Line, Mark, Output};
use acp_room::attach::{STEERS_KEY, TASK_KEY};

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    User(String),
    Agent {
        text: String,
        live: bool,
    },
    Thought(String),
    Tool {
        id: String,
        title: String,
        status: ToolCallStatus,
        kind: ToolKind,
        detail: Box<Detail>,
    },
    Permission {
        id: String,
        title: String,
        options: Vec<PermissionOption>,
        answered: bool,
    },
    Question {
        id: String,
        message: String,
        fields: Vec<Field>,
        answered: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub key: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub choices: Vec<Choice>,
    pub multi: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub value: String,
    pub title: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Default)]
pub struct Transcript {
    pub items: Vec<Item>,
    pub commands: Vec<SlashCommand>,
    pub agents: Vec<String>,
    pub options: Vec<SessionConfigOption>,
    pub me: Option<String>,
    pub running: bool,
    pub steers: bool,
    pub mirrored: bool,
    pub released: bool,
    pub tasks: Tasks,
    pub threads: Threads,
    pub images: HashMap<usize, Vec<Arc<Image>>>,
    message: Option<MessageId>,
    tools: HashMap<String, usize>,
    asks: Vec<usize>,
    asked: Option<Instant>,
    dirty: Option<usize>,
}

impl Transcript {
    pub const fn holds(&self) -> bool {
        (self.running && !self.steers) || self.mirrored
    }

    pub fn apply(&mut self, down: Down) {
        match down {
            Down::Hello { present, .. } => {
                self.agents = present
                    .into_iter()
                    .filter_map(|who| match who {
                        Participant::Agent(name) => Some(name),
                        Participant::Human(_) => None,
                    })
                    .collect();
            }
            Down::Joined { you } => self.me = Some(you.name().to_owned()),
            Down::Envelope(envelope) => self.event(envelope.event),
        }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Join {
                who: Participant::Agent(name),
            } => {
                if !self.agents.contains(&name) {
                    self.agents.push(name);
                }
            }
            Event::Leave {
                who: Participant::Agent(name),
            } => {
                self.agents.retain(|agent| *agent != name);
                if self.agents.is_empty() {
                    self.end_turn();
                    self.released = std::mem::take(&mut self.mirrored);
                }
            }
            Event::Message {
                from: Participant::Human(_),
                content,
            } => {
                self.running = true;
                let mut text = without_mentions(&unspoken(&text_of(&content)));
                let names = attached(&content);
                if !names.is_empty() {
                    text.push_str(&format!("\n\nAttached: {}", names.join(", ")));
                }
                for (name, uri) in linked(&content) {
                    text.push_str(&format!("\n[@{name}]({uri})"));
                }
                let pictures: Vec<_> = content.iter().filter_map(picture).collect();
                if !pictures.is_empty() {
                    self.images.insert(self.items.len(), pictures);
                }
                self.push(Item::User(text));
            }
            Event::Message {
                from: Participant::Agent(_),
                content,
            } => {
                let text = text_of(&content);
                let start = self
                    .items
                    .iter()
                    .rposition(|item| matches!(item, Item::User(_)))
                    .map_or(0, |ix| ix + 1);
                let mut streamed = String::new();
                self.touch(start);
                for item in &mut self.items[start..] {
                    if let Item::Agent {
                        text: part,
                        live: live @ true,
                    } = item
                    {
                        streamed.push_str(part);
                        *live = false;
                    }
                }

                let rest = text.strip_prefix(streamed.as_str()).unwrap_or(&text).trim();
                if !rest.is_empty() {
                    self.push(Item::Agent {
                        text: rest.to_owned(),
                        live: false,
                    });
                }
            }
            Event::History { updates, .. } => {
                for update in updates {
                    self.update(update, false);
                }
            }
            Event::AgentUpdate { update, .. } => self.update(update, true),
            Event::TurnEnd { .. } => self.end_turn(),
            Event::PermissionAsk { id, req, .. } => self.ask(id, req),
            Event::QuestionAsk { id, req, .. } => self.question(id, req),
            Event::PermissionAnswer {
                id: answered_id, ..
            }
            | Event::QuestionAnswer {
                id: answered_id, ..
            } => {
                let asked = self.asks.iter().position(|&ix| {
                    matches!(
                        &self.items[ix],
                        Item::Permission { id, .. } | Item::Question { id, .. } if *id == answered_id
                    )
                });
                if let Some(at) = asked {
                    let ix = self.asks.remove(at);
                    self.answer(ix);
                }
                self.resume();
            }
            _ => {}
        }
    }

    pub fn take_dirty(&mut self) -> Option<usize> {
        self.dirty.take()
    }

    fn touch(&mut self, ix: usize) {
        self.dirty = Some(self.dirty.map_or(ix, |dirty| dirty.min(ix)));
    }

    fn push(&mut self, item: Item) {
        let ix = self.items.len();
        match &item {
            Item::Tool { id, .. } => {
                self.tools.insert(id.clone(), ix);
            }
            Item::Permission { .. } | Item::Question { .. } => {
                self.asked.get_or_insert_with(Instant::now);
                self.asks.push(ix);
            }
            _ => {}
        }
        self.touch(ix);
        self.items.push(item);
    }

    fn last(&mut self) -> Option<&mut Item> {
        let ix = self.items.len().checked_sub(1)?;
        self.touch(ix);

        self.items.last_mut()
    }

    fn end_turn(&mut self) {
        self.running = false;
        for ix in std::mem::take(&mut self.asks) {
            self.answer(ix);
        }
        self.resume();
    }

    fn resume(&mut self) {
        if !self.asks.is_empty() {
            return;
        }
        let Some(asked) = self.asked.take() else {
            return;
        };
        let waited = asked.elapsed();
        for item in &mut self.items {
            if let Item::Tool {
                status: ToolCallStatus::Pending | ToolCallStatus::InProgress,
                detail,
                ..
            } = item
                && let Some(since) = detail.since.as_mut().filter(|since| **since <= asked)
            {
                *since += waited;
            }
        }
    }

    fn answer(&mut self, ix: usize) {
        self.touch(ix);
        if let Some(Item::Permission { answered, .. } | Item::Question { answered, .. }) =
            self.items.get_mut(ix)
        {
            *answered = true;
        }
    }

    fn continues(&mut self, id: Option<MessageId>) -> bool {
        let Some(id) = id else {
            return true;
        };
        let same = self.message.as_ref() == Some(&id);
        self.message = Some(id);

        same
    }

    fn ask(&mut self, id: String, req: RequestPermissionRequest) {
        let title = req.tool_call.fields.title.clone().unwrap_or_default();
        self.push(Item::Permission {
            id,
            title,
            options: req.options,
            answered: false,
        });
    }

    fn question(&mut self, id: String, req: CreateElicitationRequest) {
        let fields = match &req.mode {
            ElicitationMode::Form(form) => form
                .requested_schema
                .properties
                .iter()
                .filter_map(|(key, schema)| field(key, schema))
                .collect(),
            _ => Vec::new(),
        };
        self.push(Item::Question {
            id,
            message: req.message,
            fields,
            answered: false,
        });
    }

    fn update(&mut self, update: SessionUpdate, live: bool) {
        if self.threads.take(&update, live) {
            return;
        }
        match update {
            SessionUpdate::UserMessageChunk(chunk) => {
                if let Some(image) = picture(&chunk.content) {
                    if !matches!(self.items.last(), Some(Item::User(_))) {
                        self.push(Item::User(String::new()));
                    }
                    let ix = self.items.len() - 1;
                    self.touch(ix);
                    self.images.entry(ix).or_default().push(image);
                    return;
                }
                let text = match linked(std::slice::from_ref(&chunk.content)).pop() {
                    Some((name, uri)) => format!("[@{name}]({uri})"),
                    None => unspoken(&block_text(&chunk.content)),
                };
                match (room_prompt(&text), self.last()) {
                    (None, Some(Item::User(last))) if !live => {
                        last.push('\n');
                        last.push_str(text.trim_end());
                    }
                    (prompt, _) => self.push(Item::User(
                        prompt.unwrap_or_else(|| without_mentions(text.trim_end())),
                    )),
                }
            }
            SessionUpdate::AgentMessageChunk(chunk) => {
                let same = self.continues(chunk.message_id);
                let text = block_text(&chunk.content);
                match self.last() {
                    Some(Item::Agent {
                        text: last,
                        live: was,
                    }) if *was == live && same => last.push_str(&text),
                    _ => self.push(Item::Agent { text, live }),
                }
            }
            SessionUpdate::AgentThoughtChunk(chunk) => {
                let same = self.continues(chunk.message_id);
                let text = block_text(&chunk.content);
                match self.last() {
                    Some(Item::Thought(last)) if same => last.push_str(&text),
                    _ => self.push(Item::Thought(text)),
                }
            }
            SessionUpdate::ToolCall(call) => {
                let id = call.tool_call_id.0.to_string();
                let mut detail = match self.tool(&id) {
                    Some(Item::Tool { detail, .. }) => std::mem::take(detail),
                    _ => Box::default(),
                };
                detail.absorb(
                    call.raw_input.as_ref(),
                    Some(&call.content),
                    call.raw_output.as_ref(),
                );
                detail.time(call.status, live);
                let tool = Item::Tool {
                    id: id.clone(),
                    title: call.title,
                    status: call.status,
                    kind: call.kind,
                    detail,
                };
                match self.tool(&id) {
                    Some(item) => *item = tool,
                    None => self.push(tool),
                }
            }
            SessionUpdate::ToolCallUpdate(next) => {
                let id = next.tool_call_id.0.to_string();
                if let Some(Item::Tool {
                    title,
                    status,
                    kind,
                    detail,
                    ..
                }) = self.tool(&id)
                {
                    if let Some(next_title) = next.fields.title {
                        *title = next_title;
                    }
                    if let Some(next_status) = next.fields.status {
                        *status = next_status;
                    }
                    if let Some(next_kind) = next.fields.kind {
                        *kind = next_kind;
                    }
                    detail.absorb(
                        next.fields.raw_input.as_ref(),
                        next.fields.content.as_deref(),
                        next.fields.raw_output.as_ref(),
                    );
                    detail.time(*status, live);
                }
            }
            SessionUpdate::AvailableCommandsUpdate(update) => {
                self.commands = update
                    .available_commands
                    .into_iter()
                    .map(|command| SlashCommand {
                        name: command.name,
                        description: command.description,
                    })
                    .collect();
            }
            SessionUpdate::ConfigOptionUpdate(update) => self.options = update.config_options,
            SessionUpdate::SessionInfoUpdate(info) => {
                let steers = info.meta.as_ref().and_then(|meta| meta.get(STEERS_KEY));
                if let Some(steers) = steers.and_then(serde_json::Value::as_bool) {
                    self.steers = steers;
                }
                let mirrored = info
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.get(atrix_client::MIRROR_KEY));
                if let Some(mirrored) = mirrored.and_then(serde_json::Value::as_bool) {
                    self.mirrored = mirrored;
                }
                if let Some(task) = info.meta.as_ref().and_then(|meta| meta.get(TASK_KEY)) {
                    self.tasks.apply(task);
                }
            }
            _ => {}
        }
    }

    fn tool(&mut self, wanted: &str) -> Option<&mut Item> {
        let ix = *self.tools.get(wanted)?;
        self.touch(ix);

        self.items.get_mut(ix)
    }
}

fn block_text(block: &ContentBlock) -> String {
    text_of(std::slice::from_ref(block))
}

fn room_prompt(text: &str) -> Option<String> {
    let messages = text
        .split_once("\nNew messages:\n")
        .map(|(_, messages)| messages)
        .or_else(|| text.strip_prefix("New messages since your last turn:\n"))?;

    let said = messages
        .lines()
        .map(|line| {
            let line = line
                .strip_prefix('[')
                .and_then(|rest| rest.split_once("] "))
                .map_or(line, |(_, said)| said);
            without_mentions(line)
        })
        .collect::<Vec<_>>()
        .join("\n");

    Some(said)
}

pub const CALL: (&str, &str) = ("\n\n<voice-call>\n", "\n</voice-call>");

pub fn unspoken(text: &str) -> String {
    match text.split_once(CALL.0) {
        Some((said, rest)) => {
            let after = rest.split_once(CALL.1).map_or("", |(_, after)| after);
            format!("{said}{after}")
        }
        None => text.to_owned(),
    }
}

fn without_mentions(text: &str) -> String {
    let mut rest = text.trim_start();

    while let Some(after) = rest.strip_prefix('@') {
        rest = after
            .split_once(char::is_whitespace)
            .map_or("", |(_, tail)| tail)
            .trim_start();
    }

    rest.to_owned()
}

fn field(key: &str, schema: &ElicitationPropertySchema) -> Option<Field> {
    let (title, description, choices, multi) = match schema {
        ElicitationPropertySchema::String(text) => {
            let choices = match (&text.one_of, &text.enum_values) {
                (Some(options), _) => options.iter().map(choice).collect(),
                (None, Some(values)) => values.iter().map(|value| plain(value)).collect(),
                (None, None) => Vec::new(),
            };
            (text.title.clone(), text.description.clone(), choices, false)
        }
        ElicitationPropertySchema::Array(list) => {
            let choices = match &list.items {
                MultiSelectItems::Titled(items) => items.options.iter().map(choice).collect(),
                MultiSelectItems::String(items) => {
                    items.values.iter().map(|value| plain(value)).collect()
                }
                _ => return None,
            };
            (list.title.clone(), list.description.clone(), choices, true)
        }
        _ => return None,
    };

    Some(Field {
        key: key.to_owned(),
        title,
        description,
        choices,
        multi,
    })
}

fn choice(option: &EnumOption) -> Choice {
    Choice {
        value: option.value.clone(),
        title: option.title.clone(),
        description: option.description.clone(),
    }
}

fn plain(value: &str) -> Choice {
    Choice {
        value: value.to_owned(),
        title: value.to_owned(),
        description: None,
    }
}

fn attached(content: &[ContentBlock]) -> Vec<String> {
    content
        .iter()
        .filter(|block| !is_session(block))
        .filter_map(|block| match block {
            ContentBlock::ResourceLink(link) => Some(link.name.clone()),
            ContentBlock::Resource(resource) => Some(match &resource.resource {
                EmbeddedResourceResource::TextResourceContents(text) => file_name(&text.uri),
                EmbeddedResourceResource::BlobResourceContents(blob) => file_name(&blob.uri),
                _ => "file".to_owned(),
            }),
            _ => None,
        })
        .collect()
}

fn is_session(block: &ContentBlock) -> bool {
    let uri = match block {
        ContentBlock::ResourceLink(link) => &link.uri,
        ContentBlock::Resource(resource) => match &resource.resource {
            EmbeddedResourceResource::TextResourceContents(text) => &text.uri,
            _ => return false,
        },
        _ => return false,
    };

    SessionUri::parse(uri).is_some()
}

fn linked(content: &[ContentBlock]) -> Vec<(String, String)> {
    content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ResourceLink(link) if SessionUri::parse(&link.uri).is_some() => {
                let name = link.name.replace(['[', ']'], "");
                Some((name, link.uri.clone()))
            }
            _ => None,
        })
        .collect()
}

fn file_name(uri: &str) -> String {
    uri.rsplit('/').next().unwrap_or(uri).to_owned()
}

pub struct Tidy {
    pub body: String,
    pub files: Vec<String>,
    pub sessions: Vec<(String, SessionUri)>,
}

pub fn tidy(text: &str) -> Tidy {
    let (body, links) = links(&uncontext(text));
    let (body, bare) = bare(&body);

    let mut files = Vec::new();
    let mut sessions: Vec<(String, SessionUri)> = Vec::new();
    let mut session = |name: String, uri: SessionUri| {
        if !sessions.iter().any(|(_, known)| *known == uri) {
            sessions.push((name, uri));
        }
    };
    for (name, target) in links {
        match SessionUri::parse(&target) {
            Some(uri) => session(name, uri),
            None => files.push(name),
        }
    }
    for uri in bare {
        session("Session".to_owned(), uri);
    }

    let mut lines = Vec::new();
    for line in body.lines() {
        match line.trim().strip_prefix("Attached: ") {
            Some(listed) => files.extend(listed.split(", ").map(str::to_owned)),
            None => lines.push(line.trim_end()),
        }
    }

    Tidy {
        body: lines.join("\n").trim().to_owned(),
        files,
        sessions,
    }
}

fn uncontext(text: &str) -> String {
    let mut kept = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<context ref=") {
        kept.push_str(&rest[..start]);
        rest = rest[start..]
            .find("</context>")
            .map_or("", |end| &rest[start + end + "</context>".len()..]);
    }
    kept.push_str(rest);

    kept
}

fn bare(text: &str) -> (String, Vec<SessionUri>) {
    use atrix_client::history::SESSION;

    let mut found = Vec::new();
    let mut body = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(SESSION) {
        body.push_str(&rest[..start]);
        let tail = &rest[start + SESSION.len()..];
        let end = [tail.find(char::is_whitespace), tail.find(SESSION)]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(tail.len());
        match SessionUri::parse(&rest[start..start + SESSION.len() + end]) {
            Some(uri) => found.push(uri),
            None => body.push_str(&rest[start..start + SESSION.len() + end]),
        }
        rest = &tail[end..];
    }
    body.push_str(rest);

    (body, found)
}

fn links(text: &str) -> (String, Vec<(String, String)>) {
    let mut found = Vec::new();
    let mut body = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("[@") {
        let tail = &rest[start + 2..];
        let link = tail.split_once("](").and_then(|(name, after)| {
            let close = after.find(')')?;
            let target = &after[..close];
            (!name.contains(']') && !target.contains(char::is_whitespace))
                .then(|| (name, target, &after[close + 1..]))
        });
        match link {
            Some((name, target, after)) => {
                body.push_str(&rest[..start]);
                found.push((name.to_owned(), target.to_owned()));
                rest = after;
            }
            None => {
                body.push_str(&rest[..start + 2]);
                rest = tail;
            }
        }
    }
    body.push_str(rest);

    (body, found)
}

pub fn picture(block: &ContentBlock) -> Option<Arc<Image>> {
    let ContentBlock::Image(image) = block else {
        return None;
    };
    let format = ImageFormat::from_mime_type(&image.mime_type)?;
    let bytes = STANDARD.decode(&image.data).ok()?;

    Some(Arc::new(Image::from_bytes(format, bytes)))
}
