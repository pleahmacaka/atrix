use std::collections::HashSet;
use std::fmt;
use std::time::{Duration, Instant};

use acp_room::event::{Down, Event, Participant, agent_names, text_of};
use agent_client_protocol::v1::schema::{
    ContentBlock, ContentChunk, MessageId, SessionConfigOption, SessionUpdate,
};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::{Remote, SessionEntry, missing};

const WAIT: Duration = Duration::from_secs(60);

const GLANCE: Duration = Duration::from_secs(8);

const START: Duration = Duration::from_secs(15);

const EXCERPT: u64 = 1 << 20;

const REPLAY: Duration = Duration::from_millis(800);

pub const SESSION: &str = "atrix://session/";

pub type Frames = UnboundedReceiver<Down>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionUri {
    pub device: String,
    pub harness: String,
    pub id: String,
}

impl SessionUri {
    #[must_use]
    pub fn parse(uri: &str) -> Option<Self> {
        let mut parts = uri.trim().strip_prefix(SESSION)?.splitn(3, '/');
        let mut part = || {
            parts
                .next()
                .filter(|part| !part.is_empty())
                .map(str::to_owned)
        };

        Some(Self {
            device: part()?,
            harness: part()?,
            id: part()?,
        })
    }
}

impl fmt::Display for SessionUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{SESSION}{}/{}/{}", self.device, self.harness, self.id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Said {
    pub user: bool,
    pub text: String,
}

pub struct Line {
    pub who: String,
    pub user: bool,
    pub text: String,
    live: bool,
}

#[derive(Default)]
pub struct Log {
    pub lines: Vec<Line>,
    pub options: Vec<SessionConfigOption>,
    pub running: bool,
    pub agents: HashSet<String>,
    pub humans: HashSet<String>,
    pub me: Option<String>,
    pub hello: bool,
    ready: bool,
    gone: bool,
    asleep: bool,
    message: Option<MessageId>,
}

pub struct Window {
    pub turns: usize,
    pub from: usize,
    pub to: usize,
    pub truncated: bool,
    pub transcript: String,
}

impl Log {
    pub fn apply(&mut self, frame: &Down) {
        match frame {
            Down::Hello { present, .. } => {
                self.hello = true;
                self.agents.extend(agent_names(present.clone()));
                self.humans
                    .extend(present.iter().filter_map(|who| match who {
                        Participant::Human(name) => Some(name.clone()),
                        Participant::Agent(_) => None,
                    }));
            }
            Down::Joined { you } => self.me = Some(you.name().to_owned()),
            Down::Envelope(envelope) => self.event(&envelope.event),
        }
    }

    fn event(&mut self, event: &Event) {
        match event {
            Event::Join {
                who: Participant::Agent(name),
            } => {
                self.gone = false;
                self.asleep = false;
                self.agents.insert(name.clone());
            }
            Event::Leave {
                who: Participant::Agent(name),
            } => {
                self.agents.remove(name);
                self.gone = self.hello && self.agents.is_empty();
                self.asleep = self.agents.is_empty() && self.ready && !self.options.is_empty();
                // a replay that ends without an agent is only the history of the one still starting
                if self.agents.is_empty() && !self.hello && !self.asleep {
                    self.ready = false;
                    self.options.clear();
                }
            }
            Event::Join {
                who: Participant::Human(name),
            } => {
                self.humans.insert(name.clone());
            }
            Event::Leave {
                who: Participant::Human(name),
            } => {
                self.humans.remove(name);
            }
            Event::Message { from, content } => {
                self.ready = true;
                let text = text_of(content);
                match from {
                    Participant::Human(who) => {
                        self.running = true;
                        self.push(who, true, unmentioned(&text).to_owned());
                    }
                    Participant::Agent(who) => {
                        let mut told = String::new();
                        for line in &self.lines {
                            if line.live && line.who == *who {
                                told.push_str(&line.text);
                            }
                        }
                        // the room joins the messages of a turn without a break between them
                        if bare(&told) != bare(&text) {
                            self.lines.retain(|line| !line.live || line.who != *who);
                            self.push(who, false, text);
                        }
                    }
                }
            }
            Event::History {
                agent,
                user,
                updates,
                ..
            } => {
                self.ready = true;
                for update in updates {
                    match update {
                        SessionUpdate::UserMessageChunk(chunk) => {
                            self.add(user, true, chunk, false);
                        }
                        SessionUpdate::AgentMessageChunk(chunk) => {
                            self.add(agent, false, chunk, self.running);
                        }
                        SessionUpdate::ConfigOptionUpdate(update) => {
                            self.options.clone_from(&update.config_options);
                        }
                        _ => {}
                    }
                }
            }
            Event::AgentUpdate { agent, update } => match update {
                SessionUpdate::AgentMessageChunk(chunk) => self.add(agent, false, chunk, true),
                SessionUpdate::ConfigOptionUpdate(update) => {
                    self.ready = true;
                    self.options.clone_from(&update.config_options);
                }
                SessionUpdate::AvailableCommandsUpdate(_) => self.ready = true,
                _ => {}
            },
            Event::TurnEnd { .. } => {
                self.ready = true;
                self.running = false;
                for line in &mut self.lines {
                    line.live = false;
                }
            }
            _ => {}
        }
    }

    fn add(&mut self, who: &str, user: bool, chunk: &ContentChunk, live: bool) {
        let Some(piece) = text(&chunk.content) else {
            return;
        };
        let same =
            std::mem::replace(&mut self.message, chunk.message_id.clone()) == chunk.message_id;
        match self.lines.last_mut() {
            Some(line) if line.who == who && line.user == user && line.live == live => {
                if !same {
                    line.text.push_str("\n\n");
                }
                line.text.push_str(&piece);
            }
            _ => self.lines.push(Line {
                who: who.to_owned(),
                user,
                text: piece,
                live,
            }),
        }
    }

    fn push(&mut self, who: &str, user: bool, text: String) {
        self.lines.push(Line {
            who: who.to_owned(),
            user,
            text,
            live: false,
        });
    }

    fn settled(&self) -> bool {
        let staffed = self.asleep || !self.agents.is_empty();

        self.hello && self.ready && staffed && !self.options.is_empty()
    }

    fn of(said: Vec<Said>, user: &str, agent: &str) -> Self {
        let mut log = Self::default();
        for Said { user: human, text } in said {
            log.push(if human { user } else { agent }, human, text);
        }

        log
    }

    #[must_use]
    pub fn answer(&self, asker: &str) -> String {
        let asked = (self.lines.iter()).rposition(|line| line.user && line.who == asker);
        let said: Vec<&str> = (self.lines.iter())
            .skip(asked.map_or(0, |ix| ix + 1))
            .filter(|line| !line.user)
            .map(|line| line.text.trim())
            .collect();

        said.join("\n\n")
    }

    #[must_use]
    pub fn turns(&self) -> Vec<String> {
        let mut turns: Vec<String> = Vec::new();

        for line in &self.lines {
            let said = format!("{}: {}", line.who, line.text.trim());
            match turns.last_mut() {
                Some(turn) if !line.user => {
                    turn.push_str("\n\n");
                    turn.push_str(&said);
                }
                _ => turns.push(said),
            }
        }

        turns
    }

    #[must_use]
    pub fn window(&self, count: Option<usize>, before: Option<usize>, limit: usize) -> Window {
        let turns = self.turns();
        let to = before.unwrap_or(turns.len()).min(turns.len());
        let mut from = count.map_or(0, |count| to.saturating_sub(count));

        let mut size: usize = turns[from..to]
            .iter()
            .map(|turn| turn.chars().count() + 2)
            .sum();
        while from + 1 < to && size > limit {
            size -= turns[from].chars().count() + 2;
            from += 1;
        }
        let transcript = turns[from..to].join("\n\n");
        let truncated = transcript.chars().count() > limit;

        Window {
            turns: turns.len(),
            from,
            to,
            truncated,
            transcript: newest(&transcript, limit).to_owned(),
        }
    }

    #[must_use]
    pub fn agent(&self, harness: &str) -> Option<String> {
        self.agents
            .get(harness)
            .or_else(|| self.agents.iter().next())
            .cloned()
    }
}

pub async fn load(remote: &Remote, entry: &SessionEntry, mcp: Option<bool>) -> anyhow::Result<Log> {
    let (_room, mut down) = remote.watch(entry, mcp).await?;
    let mut log = Log::default();
    settle(&mut down, &mut log).await;
    anyhow::ensure!(
        !log.gone || !log.lines.is_empty(),
        "the agent stopped before the session opened"
    );

    Ok(log)
}

// None means that the device has no transcript file it can read, or is too old to answer
pub async fn read(
    remote: &Remote,
    entry: &SessionEntry,
    reach: u64,
) -> anyhow::Result<Option<Log>> {
    let reach = reach.to_string();
    let params = [
        ("harness", entry.harness.as_str()),
        ("id", &entry.id),
        ("reach", &reach),
    ];
    let answer = match remote.poll("said", &params).await {
        Ok(answer) => answer,
        Err(error) if missing(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    let said: Option<Vec<Said>> = serde_json::from_str(&answer)?;

    Ok(said.map(|said| Log::of(said, "user", &entry.harness)))
}

// None means that the device has no transcript file it can read, or is too old to answer
pub async fn latest(
    remote: &Remote,
    entry: &SessionEntry,
) -> anyhow::Result<Option<Vec<SessionUpdate>>> {
    let params = [("harness", entry.harness.as_str()), ("id", &entry.id)];

    match remote.poll("latest", &params).await {
        Ok(answer) => Ok(serde_json::from_str(&answer)?),
        Err(error) if missing(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

pub async fn excerpt(
    remote: &Remote,
    entry: &SessionEntry,
    limit: usize,
) -> anyhow::Result<String> {
    let found = async {
        match read(remote, entry, EXCERPT).await? {
            Some(log) if !log.lines.is_empty() => Ok(log),
            _ => load(remote, entry, None).await,
        }
    };
    let log = tokio::time::timeout(GLANCE, found)
        .await
        .context("the session did not open in time")??;

    Ok(log.window(None, None, limit).transcript)
}

pub async fn settle(down: &mut Frames, log: &mut Log) {
    let deadline = Instant::now() + WAIT;
    let mut caught = None;

    while !log.settled() && !log.gone {
        let until = if !log.hello {
            deadline
        } else if log.ready {
            *caught.get_or_insert_with(|| Instant::now() + REPLAY)
        } else {
            Instant::now() + START
        };
        let left = until
            .min(deadline)
            .saturating_duration_since(Instant::now());
        let Ok(Some(frame)) = tokio::time::timeout(left, down.recv()).await else {
            return;
        };
        log.apply(&frame);
        if let Down::Envelope(envelope) = &frame
            && matches!(envelope.event, Event::History { .. })
        {
            caught = None;
        }
    }
}

fn bare(text: &str) -> String {
    text.split_whitespace().collect()
}

fn newest(text: &str, limit: usize) -> &str {
    let start = text
        .char_indices()
        .rev()
        .nth(limit.saturating_sub(1))
        .map_or(0, |(at, _)| at);

    &text[start..]
}

fn unmentioned(text: &str) -> &str {
    text.strip_prefix('@')
        .and_then(|rest| rest.split_once(char::is_whitespace))
        .map_or(text, |(_, rest)| rest.trim_start())
}

fn text(content: &ContentBlock) -> Option<String> {
    match content {
        ContentBlock::Text(text) => Some(text.text.clone()),
        _ => None,
    }
}
