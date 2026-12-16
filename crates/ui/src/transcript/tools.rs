use std::time::{Duration, Instant};

use acp_room::event::text_of;
use agent_client_protocol::v1::schema::{ToolCallContent, ToolCallStatus};
use serde_json::Value;
use similar::{ChangeTag, TextDiff};

const TEXT_LIMIT: usize = 64 * 1024;

const DIFF_LINES: usize = 400;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Detail {
    pub input: Option<String>,
    pub output: Vec<Output>,
    pub since: Option<Instant>,
    pub took: Option<Duration>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    Text(String),
    Diff { path: String, lines: Vec<Line> },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mark {
    Added,
    Removed,
    Kept,
}

pub type Line = (Mark, String);

impl Detail {
    pub fn absorb(
        &mut self,
        input: Option<&Value>,
        content: Option<&[ToolCallContent]>,
        output: Option<&Value>,
    ) {
        if let Some(input) = input.and_then(readable) {
            self.input = Some(input);
        }
        if let Some(content) = content.filter(|content| !content.is_empty()) {
            self.output = content.iter().filter_map(shown).collect();
        }
        if self.output.is_empty()
            && let Some(text) = output.and_then(readable)
        {
            self.output = vec![Output::Text(capped(text))];
        }
    }

    pub fn time(&mut self, status: ToolCallStatus, live: bool) {
        if !live {
            return;
        }
        let running = matches!(status, ToolCallStatus::Pending | ToolCallStatus::InProgress);
        if running && self.since.is_none() {
            self.since = Some(Instant::now());
        }
        if !running && self.took.is_none() {
            self.took = self.since.map(|since| since.elapsed());
        }
    }
}

fn shown(content: &ToolCallContent) -> Option<Output> {
    match content {
        ToolCallContent::Content(content) => {
            let text = structured(unfenced(text_of(std::slice::from_ref(&content.content))));
            (!text.trim().is_empty()).then(|| Output::Text(capped(text)))
        }
        ToolCallContent::Diff(diff) => Some(Output::Diff {
            path: diff.path.display().to_string(),
            lines: lines(diff.old_text.as_deref().unwrap_or_default(), &diff.new_text),
        }),
        _ => None,
    }
}

fn lines(old: &str, new: &str) -> Vec<Line> {
    TextDiff::from_lines(old, new)
        .iter_all_changes()
        .take(DIFF_LINES)
        .map(|change| {
            let mark = match change.tag() {
                ChangeTag::Insert => Mark::Added,
                ChangeTag::Delete => Mark::Removed,
                ChangeTag::Equal => Mark::Kept,
            };
            (
                mark,
                change.value().trim_end_matches(['\r', '\n']).to_owned(),
            )
        })
        .collect()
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
