use std::io::Result;
use std::path::Path;

use agent_client_protocol::v1::schema::{ContentBlock, ContentChunk, SessionUpdate};
use atrix_client::history::Said;
use serde_json::Value;
use tokio::task::spawn_blocking;

use crate::mirror::{self, Reader};
use crate::tail::Tail;
use crate::{Host, Key, claude};

const REACH: u64 = 96 << 20;

impl Host {
    pub(crate) async fn said(&self, key: &Key, reach: u64) -> Option<Vec<Said>> {
        self.peruse(key, move |path, reader| {
            read(path, reach.min(REACH), reader)
        })
        .await
    }

    pub(crate) async fn latest(&self, key: &Key) -> Option<Vec<SessionUpdate>> {
        self.peruse(key, mirror::latest).await
    }

    async fn peruse<T: Send + 'static>(
        &self,
        key: &Key,
        read: impl FnOnce(&Path, Reader) -> Result<T> + Send + 'static,
    ) -> Option<T> {
        let reader: Reader = match tackroom::split(&key.0).0 {
            claude::ID => mirror::convert,
            "codex" => rollout,
            _ => return None,
        };
        let path = self.transcript(&key.0, &key.1).await?;

        match spawn_blocking(move || read(&path, reader)).await {
            Ok(Ok(found)) => Some(found),
            Ok(Err(error)) => {
                log::debug!("cannot read the transcript of {}: {error}", key.1);
                None
            }
            Err(_) => None,
        }
    }
}

fn read(path: &Path, reach: u64, reader: Reader) -> Result<Vec<Said>> {
    let mut updates = Vec::new();
    let mut tail = Tail::within(path, REACH, reach, mirror::weigh)?;
    let mut said: Vec<Said> = Vec::new();

    tail.read(path, REACH, |line| {
        reader(line, &mut updates);
        for update in updates.drain(..) {
            let (user, chunk) = match update {
                SessionUpdate::UserMessageChunk(chunk) => (true, chunk),
                SessionUpdate::AgentMessageChunk(chunk) => (false, chunk),
                _ => continue,
            };
            let ContentBlock::Text(text) = chunk.content else {
                continue;
            };
            match said.last_mut() {
                Some(last) if last.user == user => {
                    last.text.push_str("\n\n");
                    last.text.push_str(&text.text);
                }
                _ => said.push(Said {
                    user,
                    text: text.text,
                }),
            }
        }
    })?;

    Ok(said)
}

fn rollout(line: &[u8], updates: &mut Vec<SessionUpdate>) {
    let Ok(record) = serde_json::from_slice::<Value>(line) else {
        return;
    };
    let payload = &record["payload"];
    if record["type"] != "response_item" || payload["type"] != "message" {
        return;
    }

    for block in payload["content"].as_array().into_iter().flatten() {
        let Some(text) = block["text"].as_str() else {
            continue;
        };
        match payload["role"].as_str() {
            Some("user") => mirror::said(text, updates),
            Some("assistant") => updates.push(SessionUpdate::AgentMessageChunk(ContentChunk::new(
                ContentBlock::from(text.to_owned()),
            ))),
            _ => {}
        }
    }
}
