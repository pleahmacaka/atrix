use std::collections::HashMap;
use std::path::Path;

use acp_room::event::{Down, Envelope, Event, Participant, text_of};
use agent_client_protocol::v1::schema::{
    ContentBlock, ContentChunk, SessionId, SessionUpdate, ToolCallId,
};
use tokio::task::spawn_blocking;
use tokio_tungstenite::tungstenite::Utf8Bytes;

use crate::{Host, Key, claude, mirror};

const HEAD: usize = 96;

const REACHES: [u64; 2] = [1 << 20, 8 << 20];

struct Turn {
    asked: usize,
    end: usize,
    text: Option<String>,
}

#[derive(Default)]
struct Woven {
    before: HashMap<usize, Vec<SessionUpdate>>,
    instead: HashMap<usize, Vec<SessionUpdate>>,
}

impl Host {
    // a room stores the text of a turn as one piece, only the harness's transcript knows its parts
    pub(crate) async fn mend(&self, key: &Key, frames: Vec<Utf8Bytes>) -> Vec<Utf8Bytes> {
        let spoken = frames.iter().any(|frame| is(frame, "message"));
        if !spoken || tackroom::split(&key.0).0 != claude::ID {
            return frames;
        }
        let Some(path) = self.transcript(&key.0, &key.1).await else {
            return frames;
        };

        let whole = frames.clone();
        let author = (self.owner.clone(), key.clone());

        spawn_blocking(move || weave(frames, &path, &author))
            .await
            .unwrap_or(whole)
    }
}

fn is(frame: &str, kind: &str) -> bool {
    frame
        .get(..HEAD)
        .unwrap_or(frame)
        .contains(&format!("\"event\":{{\"type\":\"{kind}\""))
}

fn weave(frames: Vec<Utf8Bytes>, path: &Path, author: &(String, Key)) -> Vec<Utf8Bytes> {
    let events: Vec<_> = frames.iter().map(envelope).collect();
    let (asked, turns) = turns(&events);
    let Some((said, starts)) = recall(path, &asked) else {
        return frames;
    };
    let calls = calls(&events);
    let mut woven = Woven::default();
    for turn in &turns {
        if let Some(&from) = starts.get(&turn.asked) {
            place(turn, &said[from..], &calls, &mut woven);
        }
    }

    let mut mended = Vec::with_capacity(frames.len());
    let mut stamp = (0, 0);
    for (ix, frame) in frames.into_iter().enumerate() {
        if let Some(envelope) = &events[ix] {
            stamp = (envelope.seq, envelope.at);
        }
        let instead = woven.instead.remove(&ix);
        let kept = instead.is_none().then_some(frame);
        let told = (woven.before.remove(&ix).into_iter())
            .chain(instead)
            .filter(|updates| !updates.is_empty())
            .filter_map(|updates| history(updates, stamp, author));
        mended.extend(told);
        mended.extend(kept);
    }

    mended
}

fn envelope(frame: &Utf8Bytes) -> Option<Envelope> {
    if is(frame, "history") {
        return None;
    }

    match serde_json::from_str(frame).ok()? {
        Down::Envelope(envelope) => Some(*envelope),
        _ => None,
    }
}

fn turns(events: &[Option<Envelope>]) -> (Vec<(usize, String)>, Vec<Turn>) {
    let mut asked = Vec::new();
    let mut turns = Vec::new();
    let mut open = None;
    for (ix, envelope) in events.iter().enumerate() {
        match envelope.as_ref().map(|envelope| &envelope.event) {
            Some(Event::Message {
                from: Participant::Human(_),
                content,
            }) => {
                asked.push((ix, text_of(content).trim().to_owned()));
                open.get_or_insert(ix);
            }
            Some(Event::Message { content, .. }) => {
                turns.extend(open.take().map(|asked| Turn {
                    asked,
                    end: ix,
                    text: Some(text_of(content)),
                }));
            }
            Some(Event::TurnEnd { .. }) => open = None,
            _ => {}
        }
    }
    turns.extend(open.map(|asked| Turn {
        asked,
        end: events.len().saturating_sub(1),
        text: None,
    }));

    (asked, turns)
}

fn calls(events: &[Option<Envelope>]) -> HashMap<ToolCallId, usize> {
    let mut calls = HashMap::new();
    for (ix, envelope) in events.iter().enumerate() {
        if let Some(Event::AgentUpdate {
            update: SessionUpdate::ToolCall(call),
            ..
        }) = envelope.as_ref().map(|envelope| &envelope.event)
        {
            calls.entry(call.tool_call_id.clone()).or_insert(ix);
        }
    }

    calls
}

fn recall(
    path: &Path,
    asked: &[(usize, String)],
) -> Option<(Vec<SessionUpdate>, HashMap<usize, usize>)> {
    let (first, _) = asked.first()?;
    let mut found = None;
    for reach in REACHES {
        let said = mirror::spoken(path, reach).ok()?;
        let starts = starts(&said, asked);
        let whole = starts.contains_key(first);
        found = Some((said, starts));
        if whole {
            break;
        }
    }

    found
}

fn starts(said: &[SessionUpdate], asked: &[(usize, String)]) -> HashMap<usize, usize> {
    let mut starts = HashMap::new();
    let mut before = said.len();
    for (ix, text) in asked.iter().rev() {
        let found = said[..before].iter().rposition(|update| {
            matches!(
                update,
                SessionUpdate::UserMessageChunk(chunk)
                    if text_of(std::slice::from_ref(&chunk.content)).trim() == text
            )
        });
        if let Some(at) = found {
            starts.insert(*ix, at);
            before = at;
        }
    }

    starts
}

fn place(
    turn: &Turn,
    said: &[SessionUpdate],
    calls: &HashMap<ToolCallId, usize>,
    woven: &mut Woven,
) {
    let mut rest = turn.text.as_deref();
    let mut thoughts = Vec::new();
    let mut ready = Vec::new();
    let mut known = false;
    for update in said {
        match update {
            SessionUpdate::AgentThoughtChunk(_) => thoughts.push(update.clone()),
            SessionUpdate::AgentMessageChunk(chunk) => {
                let text = text_of(std::slice::from_ref(&chunk.content));
                let part = text.trim();
                if let Some(whole) = rest {
                    let Some(at) = whole.find(part) else {
                        break;
                    };
                    ready.extend(chunk_of(&whole[..at]));
                    rest = Some(&whole[at + part.len()..]);
                }
                known = true;
                ready.append(&mut thoughts);
                ready.push(update.clone());
            }
            SessionUpdate::ToolCall(call) => {
                let Some(&at) = calls.get(&call.tool_call_id) else {
                    continue;
                };
                if at > turn.end {
                    break;
                }
                ready.append(&mut thoughts);
                (woven.before.entry(at).or_default()).append(&mut ready);
            }
            _ => {}
        }
    }

    if turn.text.is_none() {
        (woven.before.entry(turn.end).or_default()).append(&mut ready);
    } else if known {
        ready.extend(rest.and_then(chunk_of));
        woven.instead.insert(turn.end, ready);
    }
}

fn chunk_of(text: &str) -> Option<SessionUpdate> {
    let text = text.trim();

    (!text.is_empty()).then(|| {
        SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::from(text.to_owned())))
    })
}

fn history(
    updates: Vec<SessionUpdate>,
    (seq, at): (u64, i64),
    (owner, (harness, id)): &(String, Key),
) -> Option<Utf8Bytes> {
    let told = Down::Envelope(Box::new(Envelope {
        seq,
        at,
        event: Event::History {
            agent: harness.clone(),
            user: owner.clone(),
            session: SessionId::new(id.clone()),
            updates,
        },
    }));

    serde_json::to_string(&told).ok().map(Utf8Bytes::from)
}
