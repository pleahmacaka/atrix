use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use acp_room::attach::TASK_KEY;
use acp_room::event::{Down, Event, Participant, text_of};
use agent_client_protocol::v1::schema::{Meta, SessionUpdate, ToolCallStatus};
use serde_json::Value;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::task::JoinHandle;

use crate::claude;

const VIEWED: Duration = Duration::from_secs(2 * 60);

const USED: Duration = Duration::from_secs(30 * 60);

const FOREVER: Duration = Duration::from_secs(24 * 60 * 60);

const LINGER: Duration = Duration::from_secs(60);

const LAST_CALL: Duration = Duration::from_millis(250);

const RESUMED: [&str; 2] = [claude::ID, "codex"];

// these run on timers inside the agent process, so ending it would silently drop them
const TIMED_TOOLS: [&str; 4] = ["CronCreate", "ScheduleWakeup", "Monitor", "TeamCreate"];

const TIMED_COMMANDS: [&str; 5] = ["/loop", "/remote-control", "/rc", "/ship", "/steward"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    Awake,
    Ending,
    Asleep,
}

pub(crate) struct Agent {
    pub task: JoinHandle<()>,
    pub resting: Arc<AtomicBool>,
    pub ready: Arc<AtomicBool>,
    pub turn: Arc<AtomicBool>,
    pub seen: Instant,
}

impl Agent {
    pub fn asleep() -> Self {
        Self::running(tokio::spawn(async {}))
    }

    pub fn running(task: JoinHandle<()>) -> Self {
        Self {
            task,
            resting: Arc::default(),
            ready: Arc::new(AtomicBool::new(true)),
            turn: Arc::default(),
            seen: Instant::now(),
        }
    }

    pub fn forgotten(&self) -> bool {
        self.state() == State::Asleep && self.seen.elapsed() >= LINGER
    }

    pub fn state(&self) -> State {
        if self.task.is_finished() {
            State::Asleep
        } else if self.resting.load(Ordering::Acquire) {
            State::Ending
        } else {
            State::Awake
        }
    }
}

struct Pulse {
    kept: bool,
    empty: bool,
    heard: Instant,
    used: bool,
    turn: Arc<AtomicBool>,
    timed: bool,
    tools: HashSet<String>,
    tasks: HashSet<String>,
}

impl Pulse {
    fn new(harness: &str, empty: bool) -> Self {
        Self {
            kept: !RESUMED.contains(&tackroom::split(harness).0),
            empty,
            heard: Instant::now(),
            used: false,
            turn: Arc::default(),
            timed: false,
            tools: HashSet::new(),
            tasks: HashSet::new(),
        }
    }

    fn left(&self) -> Duration {
        let turn = self.turn.load(Ordering::Acquire);
        let busy = turn || !self.tools.is_empty() || !self.tasks.is_empty();
        if self.kept || self.empty || self.timed || busy {
            return FOREVER;
        }
        let limit = if self.used { USED } else { VIEWED };

        limit.saturating_sub(self.heard.elapsed())
    }

    fn hear(&mut self, event: Event) {
        if matches!(event, Event::Join { .. } | Event::Leave { .. }) {
            return;
        }

        self.heard = Instant::now();
        match event {
            Event::Message {
                from: Participant::Human(_),
                content,
            } => {
                self.empty = false;
                self.used = true;
                self.turn.store(true, Ordering::Release);
                self.timed |= text_of(&content)
                    .split_whitespace()
                    .find(|word| !word.starts_with('@'))
                    .is_some_and(|word| TIMED_COMMANDS.contains(&word));
            }
            Event::TurnEnd { .. } => {
                self.turn.store(false, Ordering::Release);
                self.tools.clear();
            }
            Event::AgentUpdate { update, .. } => self.update(update),
            _ => {}
        }
    }

    fn update(&mut self, update: SessionUpdate) {
        match update {
            SessionUpdate::ToolCall(call) => {
                self.timed |= timed(call.meta.as_ref());
                self.tool(call.tool_call_id.0.to_string(), call.status);
            }
            SessionUpdate::ToolCallUpdate(call) => {
                self.timed |= timed(call.meta.as_ref());
                if let Some(status) = call.fields.status {
                    self.tool(call.tool_call_id.0.to_string(), status);
                }
            }
            SessionUpdate::SessionInfoUpdate(info) => {
                if let Some(task) = info.meta.as_ref().and_then(|meta| meta.get(TASK_KEY)) {
                    self.task(task);
                }
            }
            _ => {}
        }
    }

    fn tool(&mut self, id: String, status: ToolCallStatus) {
        if matches!(status, ToolCallStatus::Pending | ToolCallStatus::InProgress) {
            self.tools.insert(id);
        } else {
            self.tools.remove(&id);
        }
    }

    fn task(&mut self, task: &Value) {
        let Some(id) = task["asyncTaskId"].as_str() else {
            return;
        };
        match task["sessionUpdate"].as_str() {
            Some("async_task_spawned") => {
                self.tasks.insert(id.to_owned());
            }
            Some("async_task_state_update")
                if !matches!(task["state"].as_str(), Some("running" | "paused")) =>
            {
                self.tasks.remove(id);
            }
            _ => {}
        }
    }
}

fn timed(meta: Option<&Meta>) -> bool {
    meta.and_then(|meta| meta.get("claudeCode"))
        .and_then(|claude| claude["toolName"].as_str())
        .is_some_and(|tool| TIMED_TOOLS.contains(&tool))
}

pub(crate) struct Watch {
    down: UnboundedReceiver<Down>,
    pulse: Pulse,
}

impl Watch {
    pub fn new(down: UnboundedReceiver<Down>, harness: &str, empty: bool) -> Self {
        Self {
            down,
            pulse: Pulse::new(harness, empty),
        }
    }

    pub fn turn(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.pulse.turn)
    }

    // a message can arrive while the timer fires, so clients are held back before the last look
    pub async fn rest(&mut self, resting: &AtomicBool) {
        loop {
            self.quiet().await;
            resting.store(true, Ordering::Release);
            match tokio::time::timeout(LAST_CALL, self.down.recv()).await {
                Err(_) => return,
                Ok(Some(Down::Envelope(envelope))) => self.pulse.hear(envelope.event),
                Ok(_) => {}
            }
            resting.store(false, Ordering::Release);
        }
    }

    async fn quiet(&mut self) {
        loop {
            match tokio::time::timeout(self.pulse.left(), self.down.recv()).await {
                Ok(Some(Down::Envelope(envelope))) => self.pulse.hear(envelope.event),
                Ok(Some(_)) => {}
                Ok(None) => return std::future::pending().await,
                Err(_) if self.pulse.left().is_zero() => return,
                Err(_) => {}
            }
        }
    }
}
