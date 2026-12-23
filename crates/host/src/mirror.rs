use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::Duration;

use acp_room::attach::prompt::unframe;
use acp_room::event::{Event, Participant};
use acp_room::link;
use agent_client_protocol::v1::schema::{
    ContentBlock, ContentChunk, Diff, ImageContent, MessageId, Meta, SessionId, SessionInfoUpdate,
    SessionUpdate, ToolCall, ToolCallContent, ToolCallLocation, ToolCallStatus, ToolCallUpdate,
    ToolCallUpdateFields, ToolKind,
};
use atrix_client::SessionEntry;
use serde_json::{Value, json};

use crate::rooms;
use crate::tail::Tail;

const RESULT: &[u8] = b"\"tool_result\"";

const INTERRUPTED: &str = "[Request interrupted by user";

const UNANSWERED: &str = "No response requested.";

const POLL: Duration = Duration::from_millis(800);

const ALIVE: u32 = 6;

const RECENT: u64 = 8 << 20;

const REACH: u64 = 96 << 20;

const BULKY: usize = 200 << 10;

const HEAD: usize = 4 << 10;

const PAGE: u64 = 1 << 20;

const GLANCE: u64 = 128 << 10;

const SHOWN: usize = 4;

pub(crate) type Reader = fn(&[u8], &mut Vec<SessionUpdate>);

pub(crate) struct Mirror {
    pub url: String,
    pub owner: String,
    pub harness: String,
    pub session: String,
    pub transcript: PathBuf,
}

impl Mirror {
    fn who(&self) -> Participant {
        Participant::Agent(self.harness.clone())
    }

    fn history(&self, updates: Vec<SessionUpdate>) -> Event {
        Event::History {
            agent: self.harness.clone(),
            user: self.owner.clone(),
            session: SessionId::new(self.session.clone()),
            updates,
        }
    }
}

pub(crate) fn seen(owner: &str, entry: &SessionEntry) -> Event {
    Event::History {
        agent: entry.harness.clone(),
        user: owner.to_owned(),
        session: SessionId::new(entry.id.clone()),
        updates: Vec::new(),
    }
}

pub(crate) async fn run(mirror: Mirror, agents: Vec<sysinfo::Pid>) -> anyhow::Result<()> {
    let (room, mut down) = link::open(&mirror.url, None).await?;
    tokio::spawn(async move { while down.recv().await.is_some() {} });
    room.send(Event::Join { who: mirror.who() });
    let mut meta = Meta::new();
    meta.insert(atrix_client::MIRROR_KEY.to_owned(), Value::Bool(true));
    room.send(Event::AgentUpdate {
        agent: mirror.harness.clone(),
        update: SessionUpdate::SessionInfoUpdate(SessionInfoUpdate::new().meta(meta)),
    });

    let path = mirror.transcript.clone();
    let tail = tokio::task::spawn_blocking(move || recent(&path)).await??;
    let mut seen = (tail, agents);
    for round in 0_u32.. {
        let path = mirror.transcript.clone();
        let (kept, pages, alive) = tokio::task::spawn_blocking(move || {
            let (mut tail, agents) = seen;
            let pages = match tail.growth(&path) {
                Ok(Ordering::Equal) => Ok(Vec::new()),
                _ => pages(&mut tail, &path),
            };
            let alive = !round.is_multiple_of(ALIVE) || crate::live::alive(&agents);

            ((tail, agents), pages, alive)
        })
        .await?;
        seen = kept;
        for page in pages? {
            room.send(mirror.history(page));
        }
        if !alive {
            break;
        }
        tokio::time::sleep(POLL).await;
    }

    room.send(Event::Leave { who: mirror.who() });
    tokio::time::sleep(POLL).await;

    Ok(())
}

pub(crate) async fn seed(mirror: Mirror, offer: &[SessionUpdate]) -> anyhow::Result<bool> {
    let path = mirror.transcript.clone();
    let pages = tokio::task::spawn_blocking(move || {
        let mut pages = pages(&mut recent(&path)?, &path)?;
        pages.iter_mut().flatten().for_each(trim);

        std::io::Result::Ok(pages)
    })
    .await??;
    if pages.is_empty() {
        return Ok(false);
    }

    let offered = offer.iter().map(|update| Event::AgentUpdate {
        agent: mirror.harness.clone(),
        update: update.clone(),
    });
    let events = (pages.into_iter())
        .map(|page| mirror.history(page))
        .chain(offered);
    rooms::say(&mirror.url, &mirror.harness, events).await?;

    Ok(true)
}

pub(crate) fn latest(path: &Path, reader: Reader) -> std::io::Result<Vec<SessionUpdate>> {
    let mut budget = GLANCE;
    loop {
        let mut updates = Vec::new();
        Tail::within(path, REACH, budget, weigh)?
            .read(path, REACH, |line| reader(line, &mut updates))?;
        let said = (updates.iter())
            .filter(|update| {
                matches!(
                    update,
                    SessionUpdate::UserMessageChunk(_) | SessionUpdate::AgentMessageChunk(_)
                )
            })
            .count();
        if said >= SHOWN || budget >= RECENT {
            updates.iter_mut().for_each(trim);
            return Ok(updates);
        }
        budget *= 4;
    }
}

pub(crate) fn spoken(path: &Path, budget: u64) -> std::io::Result<Vec<SessionUpdate>> {
    let mut updates = Vec::new();
    Tail::within(path, REACH, budget, weigh)?.read(path, REACH, |line| {
        convert(line, &mut updates);
    })?;

    Ok(updates)
}

fn trim(update: &mut SessionUpdate) {
    let event = Event::AgentUpdate {
        agent: String::new(),
        update: update.clone(),
    };
    if let Some(Event::AgentUpdate { update: short, .. }) = event.bounded() {
        *update = short;
    }
}

fn recent(path: &Path) -> std::io::Result<Tail> {
    Tail::within(path, REACH, RECENT, weigh)
}

pub(crate) fn weigh(line: &[u8]) -> u64 {
    // a tool result this large is a base64 image, and convert() keeps only its text
    let image = line.len() > BULKY
        && line[..HEAD]
            .windows(RESULT.len())
            .any(|part| part == RESULT);

    if image { 0 } else { line.len() as u64 }
}

fn pages(tail: &mut Tail, path: &Path) -> std::io::Result<Vec<Vec<SessionUpdate>>> {
    let mut pages: Vec<Vec<SessionUpdate>> = vec![Vec::new()];
    let mut size = 0;

    tail.read(path, REACH, |line| {
        let weight = weigh(line);
        size += weight;
        if size > PAGE {
            pages.push(Vec::new());
            size = weight;
        }
        if let Some(page) = pages.last_mut() {
            convert(line, page);
        }
    })?;
    pages.retain(|page| !page.is_empty());

    Ok(pages)
}

pub(crate) fn convert(line: &[u8], updates: &mut Vec<SessionUpdate>) {
    let Ok(record) = serde_json::from_slice::<Value>(line) else {
        return;
    };
    let hidden = ["isMeta", "isSidechain", "isCompactSummary"]
        .iter()
        .any(|flag| record[*flag].as_bool() == Some(true));
    if hidden {
        return;
    }

    let content = &record["message"]["content"];
    match record["type"].as_str() {
        Some("user") => user(content, &record["toolUseResult"], updates),
        Some("assistant") => assistant(content, record["uuid"].as_str(), updates),
        _ => {}
    }
}

fn user(content: &Value, result: &Value, updates: &mut Vec<SessionUpdate>) {
    if let Some(text) = content.as_str() {
        said(text, updates);
        return;
    }

    for block in content.as_array().into_iter().flatten() {
        match block["type"].as_str() {
            Some("text") => said(block["text"].as_str().unwrap_or_default(), updates),
            Some("image") => {
                let source = &block["source"];
                if let (Some(data), Some(mime)) =
                    (source["data"].as_str(), source["media_type"].as_str())
                {
                    updates.push(SessionUpdate::UserMessageChunk(ContentChunk::new(
                        ContentBlock::Image(ImageContent::new(data, mime)),
                    )));
                }
            }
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
                if let Some((content, places)) = patch(result) {
                    fields = fields.content(content).locations(places);
                } else if !output.is_empty() && result["filePath"].is_null() {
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

fn patch(result: &Value) -> Option<(Vec<ToolCallContent>, Vec<ToolCallLocation>)> {
    let path = result["filePath"].as_str()?;
    let hunks = (result["structuredPatch"].as_array()).filter(|hunks| !hunks.is_empty())?;

    Some(
        hunks
            .iter()
            .map(|hunk| {
                let side = |other: char| {
                    (hunk["lines"].as_array().into_iter().flatten())
                        .filter_map(Value::as_str)
                        .filter(|line| !line.starts_with([other, '\\']))
                        .map(|line| line.get(1..).unwrap_or_default())
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                let line = hunk["newStart"]
                    .as_u64()
                    .and_then(|line| line.try_into().ok());

                (
                    ToolCallContent::from(Diff::new(path, side('-')).old_text(side('+'))),
                    ToolCallLocation::new(path).line(line),
                )
            })
            .unzip(),
    )
}

pub(crate) fn said(text: &str, updates: &mut Vec<SessionUpdate>) {
    let text = unframe(text)
        .or_else(|| command(text))
        .unwrap_or_else(|| text.to_owned());
    let text = text.trim();
    if text.is_empty() || text.starts_with('<') || text.starts_with(INTERRUPTED) {
        return;
    }

    updates.push(SessionUpdate::UserMessageChunk(ContentChunk::new(
        ContentBlock::from(text.to_owned()),
    )));
}

fn command(text: &str) -> Option<String> {
    let inside = |tag: &str| {
        let (_, rest) = text.split_once(&format!("<{tag}>"))?;
        let (value, _) = rest.split_once(&format!("</{tag}>"))?;

        Some(value.trim())
    };
    if !text.trim_start().starts_with("<command-") {
        return None;
    }

    Some(format!(
        "{} {}",
        inside("command-name")?,
        inside("command-args").unwrap_or_default()
    ))
}

fn assistant(content: &Value, line: Option<&str>, updates: &mut Vec<SessionUpdate>) {
    for block in content.as_array().into_iter().flatten() {
        match block["type"].as_str() {
            Some("text") => {
                let text = block["text"].as_str().unwrap_or_default();
                if !text.trim().is_empty() && text.trim() != UNANSWERED {
                    updates.push(SessionUpdate::AgentMessageChunk(
                        ContentChunk::new(ContentBlock::from(text.to_owned()))
                            .message_id(line.map(MessageId::new)),
                    ));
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
        .raw_input(input.clone())
        .meta(
            json!({ "claudeCode": { "toolName": name } })
                .as_object()
                .cloned(),
        );
    if let Some(path) = field("file_path") {
        call = call.locations(vec![ToolCallLocation::new(path)]);
    }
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
