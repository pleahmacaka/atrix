use std::collections::HashSet;
use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema::{
    ContentBlock, SessionConfigId, SessionConfigOption, SessionConfigOptionValue, SessionUpdate,
};
use anyhow::{Context, bail};
use atrix_client::acp_room::event::{Down, Event, Participant, agent_names, text_of};
use atrix_client::acp_room::link::RoomSender;
use atrix_client::{Remote, SessionEntry};
use tokio::sync::mpsc::UnboundedReceiver;

pub const NAME: &str = "chat";

const WAIT: Duration = Duration::from_secs(60);

const START: Duration = Duration::from_secs(15);

const REPLAY: Duration = Duration::from_millis(800);

const STOP: Duration = Duration::from_secs(15);

type Frames = UnboundedReceiver<Down>;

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
    ready: bool,
    hello: bool,
}

impl Log {
    fn apply(&mut self, frame: &Down) {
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
                            self.add(user, true, &chunk.content)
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

async fn settle(down: &mut Frames, log: &mut Log) {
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

struct Joined {
    room: RoomSender,
    down: Frames,
    log: Log,
    me: String,
}

async fn join(
    remote: &Remote,
    entry: &SessionEntry,
    name: &str,
    mcp: Option<bool>,
) -> anyhow::Result<Joined> {
    let (room, mut down) = remote.watch(entry, mcp).await?;
    let mut log = Log::default();
    settle(&mut down, &mut log).await;
    room.send(Event::Join {
        who: Participant::Human(name.to_owned()),
    });

    let deadline = Instant::now() + WAIT;
    let me = loop {
        if let Some(me) = log.me.clone() {
            break me;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let frame = tokio::time::timeout(left, down.recv())
            .await
            .context("the room did not answer in time")?
            .context("the session closed")?;
        log.apply(&frame);
    };

    Ok(Joined {
        room,
        down,
        log,
        me,
    })
}

impl Joined {
    fn leave(self) {
        self.room.send(Event::Leave {
            who: Participant::Human(self.me),
        });
    }
}

pub struct Reply {
    pub text: String,
    pub stop: Option<String>,
    pub done: bool,
}

pub async fn send(
    remote: &Remote,
    entry: &SessionEntry,
    text: &str,
    wait: Option<Duration>,
    mcp: Option<bool>,
) -> anyhow::Result<Option<Reply>> {
    let mut joined = join(remote, entry, NAME, mcp).await?;
    let Some(agent) = joined.log.agent(&entry.harness) else {
        joined.leave();
        bail!("the agent is not in the session");
    };
    joined.room.send(Event::Message {
        from: Participant::Human(joined.me.clone()),
        content: vec![format!("@{agent} {text}").into()],
    });

    let deadline = Instant::now() + wait.unwrap_or(WAIT);
    let mut mine = None;
    let mut reply = Reply {
        text: String::new(),
        stop: None,
        done: false,
    };

    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let Ok(Some(frame)) = tokio::time::timeout(left, joined.down.recv()).await else {
            break;
        };
        let Down::Envelope(envelope) = frame else {
            continue;
        };
        match (&envelope.event, mine) {
            (Event::Message { from, .. }, None) if from.name() == joined.me => {
                mine = Some(envelope.seq);
                if wait.is_none() {
                    break;
                }
            }
            (
                Event::Message {
                    from: Participant::Agent(_),
                    content,
                },
                Some(_),
            ) => {
                reply.text = text_of(content);
            }
            (Event::TurnEnd { stop, upto, .. }, Some(seq)) if *upto >= seq => {
                reply.stop = stop
                    .as_ref()
                    .and_then(|stop| serde_json::to_value(stop).ok())
                    .and_then(|stop| stop.as_str().map(str::to_owned));
                reply.done = true;
                break;
            }
            _ => {}
        }
    }
    joined.leave();

    if mine.is_none() {
        bail!("the message was not delivered in time");
    }

    Ok(wait.map(|_| reply))
}

pub async fn cancel(remote: &Remote, entry: &SessionEntry) -> anyhow::Result<bool> {
    let (_room, mut down) = remote.watch(entry, None).await?;
    let mut log = Log::default();
    let deadline = Instant::now() + WAIT;
    while !log.hello {
        let left = deadline.saturating_duration_since(Instant::now());
        let frame = tokio::time::timeout(left, down.recv())
            .await
            .context("the room did not answer in time")?
            .context("the session closed")?;
        log.apply(&frame);
    }
    if !log.running {
        return Ok(false);
    }

    remote.cancel(entry).await?;

    let deadline = Instant::now() + STOP;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match tokio::time::timeout(left, down.recv()).await {
            Ok(Some(Down::Envelope(envelope)))
                if matches!(envelope.event, Event::TurnEnd { .. }) =>
            {
                return Ok(true);
            }
            Ok(Some(_)) => {}
            _ => break,
        }
    }

    bail!("the turn did not stop in time")
}

pub async fn configure(
    remote: &Remote,
    entry: &SessionEntry,
    option: SessionConfigId,
    value: SessionConfigOptionValue,
) -> anyhow::Result<Vec<SessionConfigOption>> {
    let mut joined = join(remote, entry, NAME, None).await?;
    let Some(agent) = joined.log.agent(&entry.harness) else {
        joined.leave();
        bail!("the agent is not in the session");
    };
    joined.room.send(Event::Configure {
        by: joined.me.clone(),
        agent,
        option,
        value,
    });

    let deadline = Instant::now() + STOP;
    let mut options = None;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let Ok(Some(frame)) = tokio::time::timeout(left, joined.down.recv()).await else {
            break;
        };
        if let Down::Envelope(envelope) = &frame
            && let Event::AgentUpdate {
                update: SessionUpdate::ConfigOptionUpdate(update),
                ..
            } = &envelope.event
        {
            options = Some(update.config_options.clone());
            break;
        }
    }
    joined.leave();

    options.context("the agent did not confirm the change in time")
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
