use std::time::{Duration, Instant};

use acp_room::event::text_of;
use agent_client_protocol::v1::schema::{Diff, ToolCallContent, ToolCallLocation, ToolCallStatus};
use gpui_kit::SharedString;
use serde_json::Value;
use similar::{ChangeTag, TextDiff};

const TEXT_LIMIT: usize = 64 * 1024;

const DIFF_LINES: usize = 400;

const CONTEXT: usize = 3;

const DIFF_TIME: Duration = Duration::from_millis(50);

const PARSED_LIMIT: usize = 256 * 1024;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Detail {
    pub about: Option<SharedString>,
    pub input: Option<SharedString>,
    pub output: Vec<Output>,
    pub since: Option<Instant>,
    pub took: Option<Duration>,
    pub asks: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    Text(SharedString),
    Diff {
        path: SharedString,
        hunks: Vec<Hunk>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hunk {
    pub lines: Vec<Line>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub mark: Mark,
    pub number: Option<usize>,
    pub text: SharedString,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mark {
    Added,
    Removed,
    Kept,
}

impl Detail {
    pub fn absorb(
        &mut self,
        input: Option<&Value>,
        content: Option<&[ToolCallContent]>,
        places: Option<&[ToolCallLocation]>,
        output: Option<&Value>,
    ) {
        if let Some(input) = input {
            self.asks |= input.get("questions").is_some_and(Value::is_array);
            let field = |key: &str| {
                let text = input.get(key)?.as_str()?.trim();
                (!text.is_empty()).then(|| text.to_owned())
            };
            if let Some(command) = field("command") {
                self.about = field("description").map(SharedString::from);
                self.input = Some(capped(command).into());
            } else if let Some(text) = readable(input) {
                self.input = Some(capped(text).into());
            }
        }
        if let Some(content) = content.filter(|content| !content.is_empty()) {
            self.output = shown(content, places.unwrap_or_default());
        }
        if self.output.is_empty()
            && let Some(text) = output.and_then(readable)
        {
            self.output = vec![Output::Text(capped(text).into())];
        }
    }

    pub fn time(&mut self, status: ToolCallStatus, at: Option<Instant>) {
        let Some(at) = at else {
            return;
        };
        let running = matches!(status, ToolCallStatus::Pending | ToolCallStatus::InProgress);
        if running && self.since.is_none() {
            self.since = Some(at);
        }
        if !running && self.took.is_none() {
            self.took = (self.since).map(|since| at.saturating_duration_since(since));
        }
    }
}

fn shown(content: &[ToolCallContent], places: &[ToolCallLocation]) -> Vec<Output> {
    let mut places = places.iter();
    let mut shown = Vec::new();

    for part in content {
        match part {
            ToolCallContent::Content(content) => {
                let text = structured(unfenced(text_of(std::slice::from_ref(&content.content))));
                if !text.trim().is_empty() {
                    shown.push(Output::Text(capped(text).into()));
                }
            }
            ToolCallContent::Diff(diff) => {
                let line = places.next().and_then(|place| place.line);
                let changed = hunks(diff, line.map(|line| line as usize));
                let file = SharedString::from(diff.path.display().to_string());
                match shown.last_mut() {
                    Some(Output::Diff { path, hunks }) if *path == file => hunks.extend(changed),
                    _ => shown.push(Output::Diff {
                        path: file,
                        hunks: changed,
                    }),
                }
            }
            _ => {}
        }
    }

    shown
}

fn hunks(change: &Diff, line: Option<usize>) -> Vec<Hunk> {
    let start = line.or_else(|| change.old_text.is_none().then_some(1));
    let old = change.old_text.as_deref().unwrap_or_default();
    let diff = TextDiff::configure()
        .timeout(DIFF_TIME)
        .diff_lines(old, change.new_text.as_str());
    let mut hunks = Vec::new();
    let mut kept = 0usize;

    for ops in diff.grouped_ops(CONTEXT) {
        if kept >= DIFF_LINES {
            break;
        }
        let mut lines = Vec::new();

        'ops: for op in &ops {
            for change in diff.iter_changes(op) {
                if kept >= DIFF_LINES {
                    break 'ops;
                }
                let mark = match change.tag() {
                    ChangeTag::Insert => Mark::Added,
                    ChangeTag::Delete => Mark::Removed,
                    ChangeTag::Equal => Mark::Kept,
                };
                lines.push(Line {
                    mark,
                    number: start.zip(change.new_index()).map(|(at, index)| at + index),
                    text: (change.value().trim_end_matches(['\r', '\n']))
                        .to_owned()
                        .into(),
                });
                kept += 1;
            }
        }

        if !lines.is_empty() {
            hunks.push(Hunk { lines });
        }
    }

    hunks
}

fn readable(value: &Value) -> Option<String> {
    let text = match value {
        Value::Null => return None,
        Value::String(text) => text.clone(),
        Value::Object(fields) if fields.is_empty() => return None,
        Value::Object(fields) => fields
            .iter()
            .filter(|(_, value)| !value.is_null())
            .map(|(key, value)| match value {
                Value::String(text) if text.contains('\n') => format!("{key}:\n{text}"),
                Value::String(text) => format!("{key}: {text}"),
                Value::Number(_) | Value::Bool(_) => format!("{key}: {value}"),
                _ => format!(
                    "{key}: {}",
                    serde_json::to_string_pretty(value).unwrap_or_default()
                ),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => serde_json::to_string_pretty(value).unwrap_or_default(),
    };

    (!text.trim().is_empty()).then_some(text)
}

fn structured(text: String) -> String {
    if text.len() > PARSED_LIMIT {
        return text;
    }

    match serde_json::from_str::<Value>(text.trim()) {
        Ok(value @ (Value::Object(_) | Value::Array(_))) => readable(&value).unwrap_or(text),
        _ => text,
    }
}

fn unfenced(text: String) -> String {
    let trimmed = text.trim();
    let inner = trimmed
        .strip_prefix("```")
        .and_then(|rest| rest.split_once('\n'))
        .and_then(|(_, body)| body.trim_end().strip_suffix("```"));

    match inner {
        Some(body) if !body.contains("\n```") => body.trim_end().to_owned(),
        _ => text,
    }
}

fn capped(mut text: String) -> String {
    if text.len() > TEXT_LIMIT {
        let mut end = TEXT_LIMIT;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push('…');
    }

    text
}
