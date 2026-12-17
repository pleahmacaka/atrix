use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use atrix_client::find_all;
use serde_json::Value;

const GAP: char = '\0';

#[derive(Default)]
struct Doc {
    read: u64,
    partial: Vec<u8>,
    body: String,
}

impl Doc {
    fn catch_up(&mut self, path: &Path) {
        let Ok(len) = std::fs::metadata(path).map(|meta| meta.len()) else {
            *self = Self::default();
            return;
        };
        if len < self.read {
            *self = Self::default();
        }
        if len == self.read {
            return;
        }

        let mut fresh = Vec::new();
        let opened = std::fs::File::open(path).and_then(|mut file| {
            file.seek(SeekFrom::Start(self.read))?;
            file.read_to_end(&mut fresh)
        });
        if opened.is_err() {
            return;
        }
        self.read += fresh.len() as u64;

        let mut bytes = std::mem::take(&mut self.partial);
        bytes.extend_from_slice(&fresh);
        let complete = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |last| last + 1);
        self.partial = bytes.split_off(complete);

        for line in bytes.split(|byte| *byte == b'\n') {
            if let Ok(value) = serde_json::from_slice::<Value>(line)
                && spoken(&value)
            {
                self.gather(&value);
            }
        }
        self.body.shrink_to_fit();
    }

    fn gather(&mut self, value: &Value) {
        match value {
            Value::Object(map) => {
                if map.get("type").and_then(Value::as_str) == Some("tool_result") {
                    return;
                }
                for (key, value) in map {
                    match value {
                        Value::String(text) if key == "text" || key == "content" => {
                            if text.contains(GAP) {
                                self.body.push_str(&text.replace(GAP, " "));
                            } else {
                                self.body.push_str(text);
                            }
                            self.body.push(GAP);
                        }
                        _ if key == "toolUseResult" => {}
                        _ => self.gather(value),
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.gather(item);
                }
            }
            _ => {}
        }
    }

    fn first(&self, query: &str) -> Option<&str> {
        if !plain(query) {
            return self
                .body
                .split(GAP)
                .find(|text| !find_all(text, query).is_empty());
        }

        let at = position(self.body.as_bytes(), query.as_bytes())?;
        let start = self.body[..at].rfind(GAP).map_or(0, |gap| gap + 1);
        let end = self.body[at..]
            .find(GAP)
            .map_or(self.body.len(), |gap| at + gap);

        self.body.get(start..end)
    }
}

fn spoken(line: &Value) -> bool {
    let kind = line.get("type").and_then(Value::as_str);
    let meta = line.get("isMeta").and_then(Value::as_bool) == Some(true);

    !meta
        && matches!(
            kind,
            Some("user" | "assistant" | "response_item" | "event_msg")
        )
}

fn plain(query: &str) -> bool {
    query.chars().all(|c| {
        c != GAP
            && (c.is_ascii()
                || (c.to_lowercase().eq(std::iter::once(c))
                    && c.to_uppercase().eq(std::iter::once(c))))
    })
}

fn position(hay: &[u8], needle: &[u8]) -> Option<usize> {
    let (&head, rest) = needle.split_first()?;
    let (low, high) = (head.to_ascii_lowercase(), head.to_ascii_uppercase());
    let last = hay.len().checked_sub(needle.len())?;

    (0..=last).find(|&at| {
        let byte = hay[at];
        (byte == low || byte == high) && hay[at + 1..at + needle.len()].eq_ignore_ascii_case(rest)
    })
}

static DOCS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<Doc>>>>> = LazyLock::new(Mutex::default);

fn doc(path: &Path) -> Arc<Mutex<Doc>> {
    crate::lock(&DOCS)
        .entry(path.to_path_buf())
        .or_default()
        .clone()
}

pub(crate) fn find(
    path: &Path,
    query: &str,
    quote: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    if query.is_empty() {
        return None;
    }
    let doc = doc(path);
    let mut doc = crate::lock(&doc);
    doc.catch_up(path);

    quote(doc.first(query)?)
}

pub(crate) fn warm(paths: Vec<PathBuf>, threads: usize) {
    let chunk = paths.len().div_ceil(threads.max(1)).max(1);
    std::thread::scope(|scope| {
        for part in paths.chunks(chunk) {
            scope.spawn(move || {
                for path in part {
                    crate::lock(&doc(path)).catch_up(path);
                }
            });
        }
    });
}
