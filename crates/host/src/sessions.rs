use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use acp_room::event::{Event, Participant};
use acp_room::{attach, link};
use agent_client_protocol::v1::schema::{
    EnvVariable, McpServer, McpServerStdio, SessionConfigId, SessionConfigOptionValue, SessionId,
};
use anyhow::Context;
use atrix_client::remote::Workspace;
use atrix_client::session::Status;
use atrix_client::{Agent as Installed, DENIED, SessionEntry};
use futures_util::future::join_all;
use tokio::sync::{OwnedMutexGuard, oneshot};
use tokio::task::{JoinHandle, spawn_blocking};

use crate::rest::{Agent, State, Watch};
use crate::{
    Caller, Host, Key, agents, bot, claude, extensions, harness, live, lock, mirror, remote, rooms,
};

const TICK: Duration = Duration::from_millis(20);

const START_TIMEOUT: Duration = Duration::from_secs(90);

impl Host {
    async fn gate(&self, key: &Key) -> OwnedMutexGuard<()> {
        self.gates.enter(format!("{}/{}", key.0, key.1)).await
    }

    pub(crate) async fn quit(&self) {
        let running: Vec<_> = lock(&self.attached).drain().collect();
        let ended = spawn_blocking(move || {
            let sessions: Vec<&str> = running.iter().map(|(key, _)| key.1.as_str()).collect();
            live::end_agents(&sessions);
            for (_, (_, agent)) in &running {
                agent.task.abort();
            }
        });
        if let Err(error) = ended.await {
            log::warn!("cannot stop the agents: {error}");
        }
        self.stop.notify_one();
    }

    pub(crate) async fn shut(&self, key: &Key) -> anyhow::Result<()> {
        let _gate = self.gate(key).await;
        if let Some(ended) = self.close(key) {
            ended.await?;
        }

        Ok(())
    }

    pub(crate) fn close(&self, key: &Key) -> Option<JoinHandle<()>> {
        let (room, agent) = lock(&self.attached).remove(key)?;
        self.discard(&room);

        Some(end(key.1.clone(), agent))
    }

    fn discard(&self, room: &str) {
        self.remotes.forget(room);
        self.rooms.close(room);
        lock(&self.cancels).remove(room);
    }

    pub(crate) fn attached(&self) -> Vec<Key> {
        lock(&self.attached)
            .iter()
            .filter(|(_, (_, agent))| agent.state() != State::Asleep)
            .map(|(key, _)| key.clone())
            .collect()
    }

    fn held(&self, key: &Key) -> Option<(String, State)> {
        lock(&self.attached).get_mut(key).map(|(room, agent)| {
            agent.seen = Instant::now();

            (room.clone(), agent.state())
        })
    }

    pub(crate) fn seat(&self, room: &str) -> Seat<'_> {
        *lock(&self.seats).entry(room.to_owned()).or_default() += 1;

        Seat {
            host: self,
            room: room.to_owned(),
        }
    }

    fn sweep(&self) {
        let seats = lock(&self.seats).clone();
        let empty: Vec<Key> = lock(&self.attached)
            .iter()
            .filter(|(_, (room, agent))| agent.forgotten() && !seats.contains_key(room))
            .map(|(key, _)| key.clone())
            .collect();
        for key in empty {
            self.close(&key);
        }
    }

    pub(crate) fn cancel(&self, caller: Caller, key: &Key) -> String {
        if !lock(&self.roster).trusted(self.caller_id(caller)) {
            return DENIED.to_owned();
        }
        let room = lock(&self.attached)
            .get(key)
            .filter(|(_, agent)| agent.state() == State::Awake)
            .map(|(room, _)| room.clone());
        if let Some(cancel) = room.and_then(|room| lock(&self.cancels).get(&room).cloned()) {
            cancel.notify_one();
        }

        "ok".to_owned()
    }

    pub(crate) fn status(&self, key: &Key) -> Status {
        let options = lock(&self.chosen).chosen(&key.0, &key.1, None);
        let attached = lock(&self.attached);
        let agent = (attached.get(key).map(|(_, agent)| agent))
            .filter(|agent| agent.state() != State::Asleep);
        let on = |flag: &AtomicBool| flag.load(Ordering::Acquire);

        Status {
            awake: agent.is_some(),
            ready: agent.is_some_and(|agent| on(&agent.ready)),
            running: agent.is_some_and(|agent| on(&agent.turn)),
            options: options.unwrap_or_default(),
        }
    }

    pub(crate) async fn single(&self, key: &Key) -> Option<SessionEntry> {
        let find = |sessions: Vec<SessionEntry>| {
            (sessions.into_iter()).find(|entry| entry.harness == key.0 && entry.id == key.1)
        };

        match find(self.refresh(None).await) {
            Some(entry) => Some(entry),
            None => find(self.refresh(Some(key)).await),
        }
    }

    pub(crate) async fn transcript(&self, harness: &str, id: &str) -> Option<PathBuf> {
        let known = lock(&self.transcripts).get(id).cloned();
        let (harness, wanted) = (harness.to_owned(), id.to_owned());
        let found = spawn_blocking(move || {
            known
                .filter(|path| path.is_file())
                .or_else(|| crate::search::transcript(&harness, &wanted))
        })
        .await
        .ok()
        .flatten();

        let mut transcripts = lock(&self.transcripts);
        match &found {
            Some(path) => transcripts.insert(id.to_owned(), path.clone()),
            None => transcripts.remove(id),
        };

        found
    }

    pub(crate) async fn stamp(&self, key: &Key) -> String {
        // loading a session touches its transcript without adding to it, so only growth counts
        self.transcript(&key.0, &key.1)
            .await
            .and_then(|path| path.metadata().ok())
            .map(|meta| meta.len().to_string())
            .unwrap_or_default()
    }

    pub(crate) async fn refresh(&self, needed: Option<&Key>) -> Vec<SessionEntry> {
        let mut sessions = harness::list_all(needed).await;
        let live = spawn_blocking(live::live_sessions)
            .await
            .unwrap_or_default();
        self.sweep();
        let attached = self.attached();
        let held: Vec<Key> = lock(&self.attached).keys().cloned().collect();
        for key in &held {
            let listed = (sessions.iter()).any(|entry| entry.harness == key.0 && entry.id == key.1);
            // a harness lists a session only after its first turn, and some never list a nested one
            if !listed && let Some(known) = lock(&self.catalog).get(key) {
                sessions.push(known.clone());
            }
        }
        sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));

        for entry in &mut sessions {
            entry.open = attached
                .iter()
                .any(|(harness, id)| *harness == entry.harness && *id == entry.id);
            entry.live = live.contains(&entry.id);
        }
        self.remotes.tag(&mut sessions);

        *lock(&self.catalog) = sessions
            .iter()
            .map(|entry| ((entry.harness.clone(), entry.id.clone()), entry.clone()))
            .collect();

        sessions
    }

    pub(crate) async fn entry(&self, key: &Key) -> Option<SessionEntry> {
        if let Some(entry) = lock(&self.catalog).get(key) {
            return Some(entry.clone());
        }
        self.refresh(Some(key)).await;

        lock(&self.catalog).get(key).cloned()
    }

    pub(crate) async fn attach(
        &self,
        key: &Key,
        mcp: Option<bool>,
        lazy: bool,
    ) -> anyhow::Result<String> {
        let _gate = self.gate(key).await;
        match mcp {
            Some(true) => lock(&self.channels).insert(key.clone()),
            Some(false) => lock(&self.channels).remove(key),
            None => false,
        };

        let room = match self.held(key) {
            Some((room, State::Asleep)) if !lazy => {
                self.resume(key, &room, false).await?;
                room
            }
            Some((room, _)) => room,
            None => {
                let room = uuid();
                if let Err(error) = self.resume(key, &room, lazy).await {
                    self.discard(&room);
                    return Err(error);
                }
                room
            }
        };

        self.rooms.open(&room).await
    }

    pub(crate) async fn rouse(&self, key: &Key) -> anyhow::Result<()> {
        let _gate = self.gate(key).await;
        let room = loop {
            match self.held(key) {
                Some((_, State::Awake)) => return Ok(()),
                Some((room, State::Asleep)) => break room,
                Some((_, State::Ending)) => tokio::time::sleep(TICK).await,
                None => anyhow::bail!("this session is closed"),
            }
        };

        self.resume(key, &room, false).await
    }

    pub(crate) async fn tell(&self, key: &Key, error: &anyhow::Error) {
        let Some((room, _)) = self.held(key) else {
            return;
        };
        let Some(url) = self.rooms.known(&room) else {
            return;
        };
        complain(&url, &key.0, error).await;
    }

    async fn resume(&self, key: &Key, room: &str, lazy: bool) -> anyhow::Result<()> {
        let mut entry = self.entry(key).await.context("no such session")?;
        let fresh = self.rooms.known(room).is_none();
        let url = self.rooms.open(room).await?;

        if tackroom::split(&key.0).0 == claude::ID
            && let Some(transcript) = self.transcript(&key.0, &key.1).await
        {
            let recorded = transcript.clone();
            let mirror = mirror::Mirror {
                url: url.clone(),
                owner: self.owner.clone(),
                harness: entry.harness.clone(),
                session: entry.id.clone(),
                transcript,
            };
            let session = entry.id.clone();
            let agents = spawn_blocking(move || live::foreign_agents(&session)).await?;
            if !agents.is_empty() {
                let task = tokio::spawn(async move {
                    if let Err(error) = mirror::run(mirror, agents).await {
                        log::warn!("cannot mirror the session: {error:#}");
                    }
                });
                self.hold(key, room, Agent::running(task));

                return self.rooms.joined(room).await;
            }
            if fresh {
                let ran = match lazy {
                    true => spawn_blocking(move || claude::ran(&recorded)).await?,
                    false => None,
                };
                let offer = (lock(&self.chosen).offer(&key.0, &key.1, ran)).filter(|_| lazy);
                match mirror::seed(mirror, offer.as_ref().map_or(&[], |offer| &offer[..])).await {
                    Ok(true) if offer.is_some() => {
                        self.hold(key, room, Agent::asleep());
                        return Ok(());
                    }
                    Ok(_) => {}
                    Err(error) => log::warn!("cannot show the history early: {error:#}"),
                }
            }
        }

        if !fresh {
            // the harness replays the whole conversation into a room that has no history of it yet
            let seen = mirror::seen(&self.owner, &entry);
            rooms::say(&url, &entry.harness, std::iter::once(seen)).await?;
        }

        let mcp = bot::claim(&self.dir, &mut entry) || lock(&self.channels).contains(key);
        let session = Some(SessionId::new(entry.id));
        let config = lock(&self.chosen).get(&key.0, &key.1);
        let mut options = self
            .options(room, &entry.harness, entry.cwd, session, config, mcp)
            .await?;
        if let Some(workspace) = self.remotes.of(&options.cwd) {
            self.prepare_remote(&mut options, &workspace, &entry.harness, room)
                .await?;
        }
        let agent = self
            .launch(entry.harness, options, oneshot::channel().0)
            .await?;
        self.hold(key, room, agent);

        // the agent treats what was said before it joined as history and never answers it
        self.rooms.joined(room).await
    }

    fn hold(&self, key: &Key, room: &str, agent: Agent) {
        lock(&self.attached).insert(key.clone(), (room.to_owned(), agent));
    }

    pub(crate) fn room(&self, room: &str) -> Option<Key> {
        lock(&self.attached)
            .iter()
            .find(|(_, (attached, _))| attached == room)
            .map(|(key, _)| key.clone())
    }

    fn atrix_server(&self, mcp: bool, harness: &str, room: &str) -> Option<McpServer> {
        let env = vec![
            EnvVariable::new("ATRIX_HARNESS", harness),
            EnvVariable::new("ATRIX_ROOM", room),
        ];

        mcp.then(|| self.child_server("atrix", "--mcp", env))
            .flatten()
    }

    fn child_server(&self, name: &str, flag: &str, env: Vec<EnvVariable>) -> Option<McpServer> {
        let exe = std::env::current_exe().ok()?;
        let home = std::path::absolute(&self.dir).unwrap_or_else(|_| self.dir.clone());
        let port = self.me.local.unwrap_or(atrix_client::PORT);
        let mut all = vec![
            EnvVariable::new("ATRIX_HOME", home.to_string_lossy()),
            EnvVariable::new("ATRIX_PORT", port.to_string()),
        ];
        all.extend(env);

        Some(McpServer::Stdio(
            McpServerStdio::new(name, exe)
                .args(vec![flag.to_owned()])
                .env(all),
        ))
    }

    async fn prepare_remote(
        &self,
        options: &mut attach::Options,
        workspace: &Workspace,
        harness: &str,
        room: &str,
    ) -> anyhow::Result<()> {
        let env = vec![
            EnvVariable::new("ATRIX_REMOTE", &workspace.id),
            EnvVariable::new("ATRIX_ROOM", room),
        ];
        let server = self.child_server(remote::SERVER, remote::FLAG, env);

        self.remotes
            .prepare(options, workspace, harness, room, server)
            .await
    }

    fn running(&self, harness: &str) -> bool {
        self.attached().iter().any(|key| key.0 == harness)
    }

    pub(crate) fn mark_stale(&self, mut listed: Vec<Installed>) -> Vec<Installed> {
        lock(&self.upgraded).retain(|harness| self.running(harness));
        let upgraded = lock(&self.upgraded);
        for agent in &mut listed {
            agent.stale = upgraded.contains(&agent.harness);
        }

        listed
    }

    pub(crate) async fn upgrade(&self, harness: String) -> anyhow::Result<()> {
        let _installing = self.installing.lock().await;
        let upgraded = spawn_blocking(move || agents::upgrade(&harness)).await??;
        if self.running(upgraded) {
            lock(&self.upgraded).insert(upgraded.to_owned());
        }

        Ok(())
    }

    pub(crate) async fn restart(&self, harness: &str) -> anyhow::Result<()> {
        let keys: Vec<Key> = (self.attached().into_iter())
            .filter(|key| key.0 == harness)
            .collect();
        let failed: Vec<String> = join_all(keys.iter().map(|key| self.relaunch(key)))
            .await
            .into_iter()
            .filter_map(Result::err)
            .map(|error| format!("{error:#}"))
            .collect();
        lock(&self.upgraded).remove(harness);

        anyhow::ensure!(
            failed.is_empty(),
            "{} of {} sessions did not restart: {}",
            failed.len(),
            keys.len(),
            failed.join("; ")
        );

        Ok(())
    }

    async fn relaunch(&self, key: &Key) -> anyhow::Result<()> {
        let _gate = self.gate(key).await;
        let Some((room, agent)) = lock(&self.attached).remove(key) else {
            return Ok(());
        };
        end(key.1.clone(), agent).await?;

        // a sleeping agent keeps the room, so the next open can try this session again
        self.hold(key, &room, Agent::asleep());
        self.resume(key, &room, false).await
    }

    pub(crate) async fn create(
        &self,
        harness: String,
        cwd: PathBuf,
        config: Vec<(String, String)>,
        mcp: bool,
        remote: Option<String>,
    ) -> anyhow::Result<SessionEntry> {
        let workspace = remote
            .map(|id| {
                self.remotes
                    .find(&id)
                    .context("This SSH workspace no longer exists.")
            })
            .transpose()?;
        if workspace.is_none() {
            anyhow::ensure!(cwd.is_dir(), "{} is not a folder", cwd.display());
        }

        let room = uuid();
        let begun = self
            .begin(&room, &harness, cwd, config, mcp, workspace.as_ref())
            .await;
        let (id, cwd, agent) = match begun {
            Ok(begun) => begun,
            Err(error) => {
                self.discard(&room);
                return Err(error);
            }
        };

        let embeds = lock(&self.catalog)
            .values()
            .any(|known| known.harness == harness && known.embeds);
        let entry = SessionEntry {
            harness,
            id: id.0.to_string(),
            cwd,
            title: None,
            updated_at: Some(atrix_client::timestamp()),
            open: true,
            live: false,
            embeds,
            remote: workspace.map(|workspace| {
                Box::new(Workspace {
                    connected: true,
                    ..workspace
                })
            }),
        };
        harness::add(&entry);

        let key = (entry.harness.clone(), entry.id.clone());
        if mcp {
            lock(&self.channels).insert(key.clone());
        }
        lock(&self.catalog).insert(key.clone(), entry.clone());
        self.hold(&key, &room, agent);

        Ok(entry)
    }

    async fn begin(
        &self,
        room: &str,
        harness: &str,
        cwd: PathBuf,
        config: Vec<(String, String)>,
        mcp: bool,
        workspace: Option<&Workspace>,
    ) -> anyhow::Result<(SessionId, PathBuf, Agent)> {
        let mut options = self.options(room, harness, cwd, None, config, mcp).await?;
        if let Some(workspace) = workspace {
            self.prepare_remote(&mut options, workspace, harness, room)
                .await?;
        }
        let cwd = options.cwd.clone();
        let (started_tx, started) = oneshot::channel();
        let agent = self.launch(harness.to_owned(), options, started_tx).await?;
        let Ok(Ok(id)) = tokio::time::timeout(START_TIMEOUT, started).await else {
            agent.task.abort();
            anyhow::bail!("{harness} did not start a session");
        };

        Ok((id, cwd, agent))
    }

    async fn options(
        &self,
        room: &str,
        harness: &str,
        cwd: PathBuf,
        session: Option<SessionId>,
        config: Vec<(String, String)>,
        mcp: bool,
    ) -> anyhow::Result<attach::Options> {
        let atrix = self.atrix_server(mcp, harness, room);
        let (dir, name) = (self.dir.clone(), harness.to_owned());
        let (mcp_servers, additional_directories, intro) = spawn_blocking(move || {
            (
                extensions::servers(&dir, &name, atrix),
                extensions::mount(&dir, &name),
                setting(&dir, "intro"),
            )
        })
        .await?;

        Ok(attach::Options {
            url: self.rooms.open(room).await?,
            owner: Some(self.owner.clone()),
            cwd,
            history: 0,
            session,
            config: config
                .into_iter()
                .map(|(option, value)| {
                    (
                        SessionConfigId::new(option),
                        SessionConfigOptionValue::from(value.as_str()),
                    )
                })
                .collect(),
            mcp_servers,
            additional_directories,
            meta: None,
            system_prompt: None,
            intro,
            cancel: lock(&self.cancels)
                .entry(room.to_owned())
                .or_default()
                .clone(),
        })
    }

    async fn launch(
        &self,
        harness: String,
        options: attach::Options,
        started: oneshot::Sender<SessionId>,
    ) -> anyhow::Result<Agent> {
        let mut detected = agents::find(&harness).await?;
        self.remotes.dress(&mut detected, &options.url);
        let transport = attach::spawnable(&detected)?;
        let url = options.url.clone();
        let (room, heard) = link::open(&url, None).await?;

        let resting = Arc::default();
        let quiet = Arc::clone(&resting);
        let mut watch = Watch::new(heard, &harness, options.session.is_none());
        let turn = watch.turn();
        let ready: Arc<AtomicBool> = Arc::default();
        let loaded = Arc::clone(&ready);
        let task = tokio::spawn(async move {
            let mut session = options.session.clone();
            let (begun, id) = oneshot::channel();
            let failed = {
                let mut run = pin!(attach::run_reporting(
                    options,
                    harness.clone(),
                    transport,
                    begun
                ));
                let mut rest = pin!(async {
                    let Ok(id) = id.await else {
                        return std::future::pending().await;
                    };
                    session = Some(id.clone());
                    loaded.store(true, Ordering::Release);
                    let _ = started.send(id);
                    watch.rest(&quiet).await;
                });
                let failed = tokio::select! {
                    ended = &mut run => ended.err(),
                    () = &mut rest => None,
                };

                failed
            };
            // the link closes as soon as its sender is gone, and a closed link never reports a quiet agent
            drop(room);
            if let Some(session) = session {
                let ended = spawn_blocking(move || live::end_agents(&[&session.0])).await;
                if let Err(error) = ended {
                    log::warn!("cannot stop a quiet agent: {error}");
                }
            }
            if let Some(error) = failed
                && !quiet.load(Ordering::Acquire)
            {
                log::error!("agent left the room: {error:#}");
                complain(&url, &harness, &error).await;
            }
        });

        Ok(Agent {
            resting,
            ready,
            turn,
            ..Agent::running(task)
        })
    }
}

pub(crate) struct Seat<'a> {
    host: &'a Host,
    room: String,
}

impl Drop for Seat<'_> {
    fn drop(&mut self) {
        if let Some((_, agent)) = lock(&self.host.attached)
            .values_mut()
            .find(|(room, _)| *room == self.room)
        {
            agent.seen = Instant::now();
        }

        let mut seats = lock(&self.host.seats);
        if let Some(count) = seats.get_mut(&self.room) {
            *count -= 1;
            if *count == 0 {
                seats.remove(&self.room);
            }
        }
    }
}

async fn complain(url: &str, harness: &str, error: &anyhow::Error) {
    let text = format!(
        "The agent stopped. {} Send the message again to retry.",
        reason(error)
    );
    let said = Event::Message {
        from: Participant::Agent(harness.to_owned()),
        content: vec![text.into()],
    };
    if let Err(error) = rooms::say(url, harness, std::iter::once(said)).await {
        log::warn!("cannot show why the agent stopped: {error:#}");
    }
}

fn reason(error: &anyhow::Error) -> String {
    let data = error
        .downcast_ref::<agent_client_protocol::Error>()
        .and_then(|error| error.data.as_ref());
    let details = data
        .and_then(|data| data["details"].as_str().or_else(|| data.as_str()))
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{error:#}"));
    let line = details.lines().next().unwrap_or_default().trim();

    format!("{}.", line.trim_end_matches('.'))
}

fn end(session: String, agent: Agent) -> JoinHandle<()> {
    agent.resting.store(true, Ordering::Release);
    let task = agent.task;

    tokio::spawn(async move {
        // on Windows the protocol crate kills only the launcher, so npx leaves the real agent running
        let _ = spawn_blocking(move || live::end_agents(&[session.as_str()])).await;
        task.abort();
        let _ = task.await;
    })
}

fn setting(dir: &Path, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("settings.json")).ok()?;
    let settings = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    let value = settings.get(key)?.as_str()?.trim();

    (!value.is_empty()).then(|| value.to_owned())
}

fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}
