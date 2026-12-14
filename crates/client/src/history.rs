use std::collections::HashSet;
use std::fmt;
use std::time::{Duration, Instant};

use acp_room::event::{Down, Event, Participant, agent_names, text_of};
use agent_client_protocol::v1::schema::{ContentBlock, SessionConfigOption, SessionUpdate};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::{Remote, SessionEntry};

const WAIT: Duration = Duration::from_secs(60);

const START: Duration = Duration::from_secs(15);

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
    pub me: Option<String>,
    pub hello: bool,
    ready: bool,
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
                self.agents.insert(name.clone());
            }
            Event::Leave {
                who: Participant::Agent(name),
            } => {
                self.agents.remove(name);
            }
            Event::Message { from, content } => {
                self.ready = true;
                let text = text_of(content);
                match from {
                    Participant::Human(who) => {
                        self.running = true;
                        self.push(who, true, unmentioned(&text).to_owned());
                    }
                    Participant::Agent(who) => match self.lines.last_mut() {
                        Some(line) if line.live && line.who == *who => {
                            line.text = text;
                            line.live = false;
                        }
                        _ => self.push(who, false, text),
                    },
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
                            self.add(user, true, &chunk.content);
                        }
                        SessionUpdate::AgentMessageChunk(chunk) => {
                            self.add(agent, false, &chunk.content);
                        }
                        SessionUpdate::ConfigOptionUpdate(update) => {
                            self.options.clone_from(&update.config_options);
                        }
                        _ => {}
                    }
                }
            }
            Event::AgentUpdate { agent, update } => match update {
                SessionUpdate::AgentMessageChunk(chunk) => {
                    let Some(piece) = text(&chunk.content) else {
                        return;
                    };
                    match self.lines.last_mut() {
                        Some(line) if line.live && line.who == *agent => line.text.push_str(&piece),
                        _ => self.lines.push(Line {
                            who: agent.clone(),
                            user: false,
                            text: piece,
                            live: true,
                        }),
                    }
                }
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

    fn add(&mut self, who: &str, user: bool, content: &ContentBlock) {
        let Some(piece) = text(content) else {
            return;
        };
        match self.lines.last_mut() {
            Some(line) if line.who == who && line.user == user => line.text.push_str(&piece),
            _ => self.push(who, user, piece),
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

    Ok(log)
}

pub async fn settle(down: &mut Frames, log: &mut Log) {
    let deadline = Instant::now() + WAIT;

    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let idle = if log.ready {
            REPLAY
        } else if log.hello && !log.agents.is_empty() {
            START
        } else {
            left
        };
        let Ok(Some(frame)) = tokio::time::timeout(idle.min(left), down.recv()).await else {
            return;
        };
        log.apply(&frame);
    }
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
