use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use acp_room::attach::prompt::unframe;
use acp_room::event::{Event, Participant};
use acp_room::link;
use agent_client_protocol::v1::schema::{
    ContentBlock, ContentChunk, Diff, Meta, SessionId, SessionInfoUpdate, SessionUpdate, ToolCall,
    ToolCallContent, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
};
use serde_json::Value;

const POLL: Duration = Duration::from_millis(800);

const PAGE: usize = 200;

pub(crate) struct Mirror {
    pub url: String,
    pub owner: String,
    pub harness: String,
    pub session: String,
    pub transcript: PathBuf,
}

pub(crate) async fn run(mirror: Mirror) -> anyhow::Result<()> {
    let (room, _down) = link::open(&mirror.url, None).await?;
    let agent = mirror.harness.clone();
    room.send(Event::Join {
        who: Participant::Agent(agent.clone()),
    });
    let mut meta = Meta::new();
    meta.insert(atrix_client::MIRROR_KEY.to_owned(), Value::Bool(true));
    room.send(Event::AgentUpdate {
        agent: agent.clone(),
        update: SessionUpdate::SessionInfoUpdate(SessionInfoUpdate::new().meta(meta)),
    });

    let agents = crate::live::foreign_agents(&mirror.session);
    let mut tail = Tail::default();
    loop {
        let path = mirror.transcript.clone();
        let (read, updates) = tokio::task::spawn_blocking(move || {
            let updates = tail.read(&path);

            (tail, updates)
        })
        .await?;
        tail = read;
        let updates = updates?;
        for page in updates.chunks(PAGE) {
            room.send(Event::History {
                agent: agent.clone(),
                user: mirror.owner.clone(),
                session: SessionId::new(mirror.session.clone()),
                updates: page.to_vec(),
            });
        }
        if !crate::live::alive(&agents) {
            break;
        }
        tokio::time::sleep(POLL).await;
    }

    room.send(Event::Leave {
        who: Participant::Agent(agent),
    });
    tokio::time::sleep(POLL).await;

    Ok(())
}

#[derive(Default)]
struct Tail {
    offset: u64,
    partial: Vec<u8>,
}

impl Tail {
    fn read(&mut self, path: &Path) -> anyhow::Result<Vec<SessionUpdate>> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        if length < self.offset {
            *self = Self::default();
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut fresh = Vec::new();
        file.read_to_end(&mut fresh)?;
        self.offset += fresh.len() as u64;
        self.partial.extend_from_slice(&fresh);

        let Some(end) = self.partial.iter().rposition(|byte| *byte == b'\n') else {
            return Ok(Vec::new());
        };
        let complete: Vec<u8> = self.partial.drain(..=end).collect();
        let mut updates = Vec::new();
        for line in complete.split(|byte| *byte == b'\n') {
            convert(line, &mut updates);
        }

        Ok(updates)
    }
}

fn convert(line: &[u8], updates: &mut Vec<SessionUpdate>) {
    let Ok(record) = serde_json::from_slice::<Value>(line) else {
        return;
    };
    if record["isMeta"].as_bool() == Some(true) || record["isSidechain"].as_bool() == Some(true) {
        return;
    }

    let content = &record["message"]["content"];
    match record["type"].as_str() {
        Some("user") => user(content, updates),
        Some("assistant") => assistant(content, updates),
        _ => {}
    }
}

fn user(content: &Value, updates: &mut Vec<SessionUpdate>) {
    if let Some(text) = content.as_str() {
        said(text, updates);
        return;
    }

    for block in content.as_array().into_iter().flatten() {
        match block["type"].as_str() {
            Some("text") => said(block["text"].as_str().unwrap_or_default(), updates),
            Some("tool_result") => {
                let Some(id) = block["tool_use_id"].as_str() else {
                    continue;
                };
                let status = if block["is_error"].as_bool() == Some(true) {
                    ToolCallStatus::Failed
                } else {
                    ToolCallStatus::Completed
                };
                let output = result_text(&block["content"]);
                let mut fields = ToolCallUpdateFields::new().status(status);
                if !output.is_empty() {
                    fields = fields.content(vec![ToolCallContent::from(output)]);
                }
                updates.push(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                    id.to_owned(),
                    fields,
                )));
            }
            _ => {}
        }
    }
}

fn said(text: &str, updates: &mut Vec<SessionUpdate>) {
    let text = unframe(text).unwrap_or_else(|| text.to_owned());
    let text = text.trim();
    if text.is_empty() || text.starts_with('<') {
        return;
    }

    updates.push(SessionUpdate::UserMessageChunk(ContentChunk::new(
        ContentBlock::from(text.to_owned()),
    )));
}

fn assistant(content: &Value, updates: &mut Vec<SessionUpdate>) {
    for block in content.as_array().into_iter().flatten() {
        match block["type"].as_str() {
            Some("text") => {
                let text = block["text"].as_str().unwrap_or_default();
                if !text.trim().is_empty() {
                    updates.push(SessionUpdate::AgentMessageChunk(ContentChunk::new(
                        ContentBlock::from(text.to_owned()),
                    )));
                }
            }
            Some("thinking") => {
                let text = block["thinking"].as_str().unwrap_or_default();
                if !text.trim().is_empty() {
                    updates.push(SessionUpdate::AgentThoughtChunk(ContentChunk::new(
                        ContentBlock::from(text.to_owned()),
                    )));
                }
            }
            Some("tool_use") => {
                if let Some(call) = tool(block) {
                    updates.push(SessionUpdate::ToolCall(call));
                }
            }
            _ => {}
        }
    }
}

fn tool(block: &Value) -> Option<ToolCall> {
    let id = block["id"].as_str()?;
    let name = block["name"].as_str().unwrap_or("Tool");
    let input = &block["input"];
    let field = |key: &str| input[key].as_str().map(str::to_owned);

    let (kind, detail) = match name {
        "Read" => (ToolKind::Read, field("file_path")),
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => (ToolKind::Edit, field("file_path")),
        "Bash" | "PowerShell" => (ToolKind::Execute, field("command")),
        "Grep" | "Glob" => (ToolKind::Search, field("pattern")),
        "WebFetch" => (ToolKind::Fetch, field("url")),
        "WebSearch" => (ToolKind::Fetch, field("query")),
        "Task" | "Agent" => (ToolKind::Think, field("description")),
        _ => (ToolKind::Other, None),
    };
    let title = match detail {
        Some(detail) => format!("{name} {detail}"),
        None => name.to_owned(),
    };

    let mut call = ToolCall::new(id.to_owned(), title)
        .kind(kind)
        .status(ToolCallStatus::InProgress)
        .raw_input(input.clone());
    if let (Some(path), Some(new)) = (field("file_path"), edited(name, input)) {
        call = call.content(vec![ToolCallContent::from(
            Diff::new(path, new).old_text(field("old_string")),
        )]);
    }

    Some(call)
}

fn edited(name: &str, input: &Value) -> Option<String> {
    match name {
        "Edit" => input["new_string"].as_str().map(str::to_owned),
        "Write" => input["content"].as_str().map(str::to_owned),
        _ => None,
    }
}

fn result_text(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.to_owned();
    }

    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
