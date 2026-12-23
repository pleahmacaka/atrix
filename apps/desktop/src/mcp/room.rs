use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema::{
    ContentBlock, SessionConfigId, SessionConfigKind, SessionConfigOption,
    SessionConfigOptionValue, SessionUpdate,
};
use anyhow::{Context, bail, ensure};
use atrix_client::acp_room::event::{Down, Event, Participant};
use atrix_client::acp_room::link::RoomSender;
use atrix_client::history::{self, Frames, Log, settle};
use atrix_client::{Remote, SessionEntry};

pub const NAME: &str = "chat";

const WAIT: Duration = Duration::from_secs(60);

const STOP: Duration = Duration::from_secs(15);

const START: Duration = Duration::from_secs(15);

const TICK: Duration = Duration::from_millis(100);

struct Entered {
    room: RoomSender,
    down: Frames,
    log: Log,
    woken: bool,
}

struct Joined {
    room: RoomSender,
    down: Frames,
    log: Log,
    woken: bool,
    me: String,
}

pub async fn borrowed(remote: &Remote, entry: &SessionEntry) -> bool {
    remote.attached().await.is_ok_and(|open| {
        !open
            .iter()
            .any(|(harness, id)| *harness == entry.harness && *id == entry.id)
    })
}

pub async fn give_back(remote: &Remote, entry: &SessionEntry, log: &Log) {
    if log.humans.is_empty()
        && let Err(error) = remote.close(entry).await
    {
        log::warn!("cannot close the session after reading it: {error:#}");
    }
}

async fn until<T>(
    down: &mut Frames,
    log: &mut Log,
    found: impl Fn(&Log) -> Option<T>,
) -> anyhow::Result<T> {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(found) = found(log) {
            return Ok(found);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let frame = tokio::time::timeout(left, down.recv())
            .await
            .context("the room did not answer in time")?
            .context("the session closed")?;
        log.apply(&frame);
    }
}

async fn enter(
    remote: &Remote,
    entry: &SessionEntry,
    mcp: Option<bool>,
) -> anyhow::Result<Entered> {
    let mut log = Log::default();
    if remote.status(entry).await?.is_none() {
        let (room, mut down) = remote.watch(entry, mcp).await?;
        settle(&mut down, &mut log).await;
        let woken = log.agents.is_empty();

        return Ok(Entered {
            room,
            down,
            log,
            woken,
        });
    }

    let (room, mut down) = remote.live(entry, mcp).await?;
    until(&mut down, &mut log, |log| log.hello.then_some(())).await?;

    // an agent treats what was said before it joined as history and never answers it
    let mut woken = log.agents.is_empty();
    if woken {
        tokio::time::timeout(WAIT, remote.wake(entry))
            .await
            .context("the agent did not start in time")??;
        until(&mut down, &mut log, |log| {
            (!log.agents.is_empty()).then_some(())
        })
        .await
        .context("the agent did not start")?;
    }
    woken |= starting(remote, entry).await?;

    Ok(Entered {
        room,
        down,
        log,
        woken,
    })
}

async fn starting(remote: &Remote, entry: &SessionEntry) -> anyhow::Result<bool> {
    let began = Instant::now();
    let mut waited = false;
    while let Some(status) = remote.status(entry).await?.filter(|status| !status.ready) {
        ensure!(status.awake, "the agent stopped before the session opened");
        waited = true;
        if began.elapsed() >= START {
            break;
        }
        tokio::time::sleep(TICK).await;
    }

    Ok(waited)
}

pub async fn resume(
    remote: &Remote,
    entry: &SessionEntry,
    mcp: Option<bool>,
) -> anyhow::Result<bool> {
    let Some(status) = remote.status(entry).await? else {
        return Ok(history::load(remote, entry, mcp).await?.running);
    };
    enter(remote, entry, mcp).await?;

    Ok(status.running)
}

async fn join(
    remote: &Remote,
    entry: &SessionEntry,
    name: &str,
    mcp: Option<bool>,
) -> anyhow::Result<Joined> {
    let Entered {
        room,
        mut down,
        mut log,
        woken,
    } = enter(remote, entry, mcp).await?;
    room.send(Event::Join {
        who: Participant::Human(name.to_owned()),
    });
    let me = until(&mut down, &mut log, |log| log.me.clone()).await?;

    Ok(Joined {
        room,
        down,
        log,
        woken,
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
    let agent = (joined.log.agent(&entry.harness)).unwrap_or_else(|| entry.harness.clone());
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
        joined.log.apply(&frame);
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
    reply.text = joined.log.answer(&joined.me);
    joined.leave();

    if mine.is_none() {
        bail!("the message was not delivered in time");
    }

    Ok(wait.map(|_| reply))
}

pub async fn cancel(remote: &Remote, entry: &SessionEntry) -> anyhow::Result<bool> {
    let (_room, mut down) = match remote.status(entry).await? {
        Some(status) if !status.running => return Ok(false),
        Some(_) => remote.live(entry, None).await?,
        None => remote.watch(entry, None).await?,
    };
    let mut log = Log::default();
    until(&mut down, &mut log, |log| log.hello.then_some(())).await?;

    // a turn that ended before the room opened never reports its end here
    let running = match remote.status(entry).await? {
        Some(status) => status.running,
        None => log.running,
    };
    if !running {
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
    let agent = (joined.log.agent(&entry.harness)).unwrap_or_else(|| entry.harness.clone());
    joined.room.send(Event::Configure {
        by: joined.me.clone(),
        agent,
        option: option.clone(),
        value: value.clone(),
    });

    let limit = if joined.woken { WAIT } else { STOP };
    let deadline = Instant::now() + limit;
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
            && (!joined.woken || set(&update.config_options, &option, &value))
        {
            options = Some(update.config_options.clone());
            break;
        }
    }
    joined.leave();

    options.context("the agent did not confirm the change in time")
}

// an agent that just started reports its old options before it takes the change
fn set(
    options: &[SessionConfigOption],
    wanted: &SessionConfigId,
    value: &SessionConfigOptionValue,
) -> bool {
    (options.iter())
        .filter(|option| option.id == *wanted)
        .any(|option| match &option.kind {
            SessionConfigKind::Select(select) => {
                *value == SessionConfigOptionValue::from(select.current_value.clone())
            }
            SessionConfigKind::Boolean(boolean) => {
                *value == SessionConfigOptionValue::from(boolean.current_value)
            }
            _ => false,
        })
}
