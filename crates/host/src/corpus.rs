use std::cmp::Ordering as Growth;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use atrix_client::find_all;
use serde_json::Value;

use crate::mirror::weigh;
use crate::tail::Tail;

const GAP: char = '\0';

const RECENT: u64 = 32 << 20;

const IDLE: Duration = Duration::from_secs(4 * 60 * 60);

#[derive(Default)]
struct Doc {
    tail: Tail,
    body: String,
}

impl Doc {
    fn catch_up(&mut self, path: &Path) {
        match self.tail.growth(path) {
            Ok(Growth::Equal) => return,
            Ok(Growth::Greater) => {}
            Ok(Growth::Less) => *self = Self::default(),
            Err(_) => {
                *self = Self::default();
                return;
            }
        }

        let mut tail = std::mem::take(&mut self.tail);
        let read = tail.read(path, RECENT, |line| {
            if weigh(line) == 0 {
                return;
            }
            if let Ok(value) = serde_json::from_slice::<Value>(line)
                && spoken(&value)
            {
                self.gather(&value);
            }
        });
        self.tail = tail;

        if let Err(error) = read {
            log::debug!("cannot search {}: {error}", path.display());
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

static SEARCHES: AtomicU64 = AtomicU64::new(0);

pub(crate) async fn drop_when_idle() {
    let latest = SEARCHES.fetch_add(1, Ordering::Relaxed) + 1;
    tokio::time::sleep(IDLE).await;

    if SEARCHES.load(Ordering::Relaxed) == latest {
        *crate::lock(&DOCS) = HashMap::new();
    }
}
