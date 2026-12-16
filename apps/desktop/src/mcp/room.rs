use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema::{
    ContentBlock, SessionConfigId, SessionConfigOption, SessionConfigOptionValue, SessionUpdate,
};
use anyhow::{Context, bail};
use atrix_client::acp_room::event::{Down, Event, Participant, text_of};
use atrix_client::acp_room::link::RoomSender;
use atrix_client::history::{Frames, Log, settle};
use atrix_client::{Remote, SessionEntry};

pub const NAME: &str = "chat";

const WAIT: Duration = Duration::from_secs(60);

const STOP: Duration = Duration::from_secs(15);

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
    extra: Vec<ContentBlock>,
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
        content: std::iter::once(format!("@{agent} {text}").into())
            .chain(extra)
            .collect(),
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
