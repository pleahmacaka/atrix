mod agents;
mod roster;

use std::collections::{HashMap, HashSet};
use std::fs::{File, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use acp_room::attach;
use acp_room::link;
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    Implementation, InitializeRequest, ListSessionsRequest, SessionConfigId,
    SessionConfigOptionValue, SessionId, SessionInfo, SetSessionTitleRequest,
};
use agent_client_protocol::{Agent, Client, DynConnectTo, Error};
use anyhow::Context;
use atrix_client::{
    ALPN, Agent as Installed, DENIED, Hit, INVITE_LIFETIME, Member, Remote, SessionEntry, find_all,
};
use futures_util::{SinkExt, StreamExt};
use iroh::endpoint::{Connection, presets};
use iroh::{Endpoint, EndpointId, SecretKey};
use percent_encoding::percent_decode_str;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;

use crate::roster::Roster;

const HISTORY: usize = 50;

const START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

const SEARCH_LIMIT: usize = 200;

const SNIPPET_BEFORE: usize = 40;

const SNIPPET_AFTER: usize = 120;

type Key = (String, String);

pub struct Config {
    pub port: u16,
    pub token: String,
    pub owner: String,
    pub name: String,
    pub dir: PathBuf,
    pub version: String,
}

pub struct Host {
    me: Remote,
    version: String,
    stop: Notify,
    owner: String,
    rooms: String,
    catalog: Mutex<HashMap<Key, SessionEntry>>,
    attached: Mutex<HashMap<Key, (String, JoinHandle<()>)>>,
    roster: Mutex<Roster>,
    invites: Mutex<HashMap<String, Instant>>,
    redeemed: Mutex<HashSet<String>>,
    transcripts: Mutex<HashMap<String, PathBuf>>,
    upgraded: Mutex<HashSet<String>>,
    installing: tokio::sync::Mutex<()>,
}

#[derive(Clone, Copy)]
enum Caller {
    Local,
    Peer(EndpointId),
}

enum Target {
    Sessions,
    Session {
        key: Key,
        since: Option<u64>,
    },
    Close(Key),
    Stamp(Key),
    Retitle(Key, String),
    Devices,
    Pair(String),
    Invite,
    Revoke(String),
    Redeemed(String),
    Redeem(String),
    Join(Vec<Member>),
    Sync(Vec<Member>),
    Trust(EndpointId),
    Unpair(EndpointId),
    Rename(EndpointId, String),
    Harnesses,
    Agents,
    Upgrade(String),
    Restart(String),
    New {
        harness: String,
        cwd: PathBuf,
        config: Vec<(String, String)>,
    },
    Me,
    Version,
    Search(String),
    Tunnel(EndpointId),
    Quit,
}

pub async fn start(config: Config) -> anyhow::Result<Arc<Host>> {
    let internal = TcpListener::bind("127.0.0.1:0").await?;
    let rooms = format!("ws://{}", internal.local_addr()?);
    tokio::spawn(async move {
        if let Err(error) = acp_room::serve::serve(internal, None).await {
            log::error!("room server stopped: {error:#}");
        }
    });

    let gateway = TcpListener::bind(("127.0.0.1", config.port))
        .await
        .with_context(|| format!("cannot listen on port {}", config.port))?;
    let endpoint = Endpoint::builder(presets::N0)
        .secret_key(secret(&config.dir)?)
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await?;
    atrix_client::use_endpoint(endpoint.clone());

    let me = Remote {
        id: endpoint.id(),
        name: config.name,
        token: config.token,
        local: Some(config.port),
    };
    let host = Arc::new(Host {
        roster: Mutex::new(Roster::load(&config.dir, &me)),
        me,
        version: config.version,
        stop: Notify::new(),
        owner: config.owner,
        rooms,
        catalog: Mutex::new(HashMap::new()),
        attached: Mutex::new(HashMap::new()),
        invites: Mutex::new(HashMap::new()),
        redeemed: Mutex::new(HashSet::new()),
        transcripts: Mutex::new(HashMap::new()),
        upgraded: Mutex::new(HashSet::new()),
        installing: tokio::sync::Mutex::new(()),
    });

    let peers = host.clone();
    tokio::spawn(async move {
        while let Some(incoming) = endpoint.accept().await {
            let host = peers.clone();
            tokio::spawn(async move {
                match incoming.await {
                    Ok(connection) => host.relay(connection).await,
                    Err(error) => log::warn!("peer could not connect: {error:#}"),
                }
            });
        }
    });

    let accept = host.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = gateway.accept().await {
            let host = accept.clone();
            tokio::spawn(async move {
                if let Err(error) = host.handle(stream, Caller::Local).await {
                    log::warn!("connection ended: {error:#}");
                }
            });
        }
    });

    host.spread();

    Ok(host)
}

impl Host {
    #[must_use]
    pub fn me(&self) -> Remote {
        Remote {
            name: lock(&self.roster)
                .name()
                .unwrap_or_else(|| self.me.name.clone()),
            ..self.me.clone()
        }
    }

    async fn relay(self: Arc<Self>, connection: Connection) {
        let caller = Caller::Peer(connection.remote_id());

        while let Ok((send, recv)) = connection.accept_bi().await {
            let host = self.clone();
            tokio::spawn(async move {
                if let Err(error) = host.handle(tokio::io::join(recv, send), caller).await {
                    log::warn!("peer connection ended: {error:#}");
                }
            });
        }
    }

    async fn handle<S>(self: Arc<Self>, stream: S, caller: Caller) -> anyhow::Result<()>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let mut target = None;
        let mut ws =
            tokio_tungstenite::accept_hdr_async(stream, |request: &Request, response: Response| {
                target = Some(self.target(request)?);

                Ok(response)
            })
            .await?;

        let answer = match target {
            Some(Target::Session { key, since }) => {
                let room = self.attach(&key).await?;
                return proxy(ws, &self.rooms, &room, since).await;
            }
            Some(Target::Sessions) => serde_json::to_string(&self.refresh().await)?,
            Some(Target::Devices) => serde_json::to_string(&lock(&self.roster).present())?,
            Some(Target::Pair(link)) => {
                self.pair(&link)?;
                "ok".to_owned()
            }
            Some(Target::Invite) => match caller {
                Caller::Local => self.invite(),
                Caller::Peer(_) => DENIED.to_owned(),
            },
            Some(Target::Revoke(link)) => {
                self.revoke(&link);
                "ok".to_owned()
            }
            Some(Target::Redeemed(link)) => match caller {
                Caller::Local if self.redeemed(&link) => "yes".to_owned(),
                _ => "no".to_owned(),
            },
            Some(Target::Redeem(code)) => self.redeem(&code),
            Some(Target::Join(incoming)) => serde_json::to_string(&self.join(&incoming))?,
            Some(Target::Sync(incoming)) => match self.sync(caller, &incoming) {
                Some(roster) => serde_json::to_string(&roster)?,
                None => DENIED.to_owned(),
            },
            Some(Target::Trust(id)) => self.trust(caller, id),
            Some(Target::Unpair(id)) => self.unpair(caller, id),
            Some(Target::Rename(id, name)) => {
                self.rename(id, &name);
                "ok".to_owned()
            }
            Some(Target::Close(key)) => {
                self.close(&key);
                "ok".to_owned()
            }
            Some(Target::Stamp((_, id))) => self.stamp(&id),
            Some(Target::Retitle((harness, id), title)) => {
                retitle(&harness, &id, &title).await?;
                "ok".to_owned()
            }
            Some(Target::Harnesses) => serde_json::to_string(&agents::harnesses())?,
            Some(Target::Agents) => {
                let listed = tokio::task::spawn_blocking(agents::agents).await?;
                serde_json::to_string(&self.mark_stale(listed))?
            }
            Some(Target::Upgrade(harness)) => match caller {
                Caller::Local => {
                    self.upgrade(harness).await?;
                    "ok".to_owned()
                }
                Caller::Peer(_) => DENIED.to_owned(),
            },
            Some(Target::Restart(harness)) => match caller {
                Caller::Local => {
                    self.restart(&harness).await?;
                    "ok".to_owned()
                }
                Caller::Peer(_) => DENIED.to_owned(),
            },
            Some(Target::New {
                harness,
                cwd,
                config,
            }) => serde_json::to_string(&self.create(harness, cwd, config).await?)?,
            Some(Target::Search(query)) => serde_json::to_string(&self.search(query).await)?,
            Some(Target::Me) => match caller {
                Caller::Local => {
                    serde_json::json!({ "link": self.me().link(), "version": self.version })
                        .to_string()
                }
                Caller::Peer(_) => DENIED.to_owned(),
            },
            Some(Target::Version) => self.version.clone(),
            Some(Target::Tunnel(id)) => match caller {
                Caller::Local => atrix_client::tunnel(id).await?.to_string(),
                Caller::Peer(_) => DENIED.to_owned(),
            },
            Some(Target::Quit) => match caller {
                Caller::Local => {
                    self.quit();
                    "ok".to_owned()
                }
                Caller::Peer(_) => DENIED.to_owned(),
            },
            None => return Ok(()),
        };

        ws.send(Message::text(answer)).await?;
        ws.close(None).await?;

        Ok(())
    }

    fn target(&self, request: &Request) -> Result<Target, ErrorResponse> {
        let params: HashMap<String, String> = request
            .uri()
            .query()
            .unwrap_or_default()
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .map(|(name, value)| {
                (
                    name.to_owned(),
                    percent_decode_str(value).decode_utf8_lossy().into_owned(),
                )
            })
            .collect();

        let path = request.uri().path().trim_matches('/');
        if path == "redeem" {
            return params
                .get("code")
                .map(|code| Target::Redeem(code.clone()))
                .ok_or_else(|| reject(StatusCode::BAD_REQUEST, "code is required"));
        }

        if params.get("token") != Some(&self.me.token) {
            return Err(reject(StatusCode::UNAUTHORIZED, "wrong token"));
        }

        let key = || match (params.get("harness"), params.get("id")) {
            (Some(harness), Some(id)) => Ok((harness.clone(), id.clone())),
            _ => Err(reject(
                StatusCode::BAD_REQUEST,
                "harness and id are required",
            )),
        };
        let roster = || {
            params
                .get("roster")
                .and_then(|text| serde_json::from_str(text).ok())
                .ok_or_else(|| reject(StatusCode::BAD_REQUEST, "roster is required"))
        };
        let harness = || {
            params
                .get("harness")
                .cloned()
                .ok_or_else(|| reject(StatusCode::BAD_REQUEST, "harness is required"))
        };
        let device = || {
            params
                .get("device")
                .and_then(|id| id.parse().ok())
                .ok_or_else(|| reject(StatusCode::BAD_REQUEST, "device is required"))
        };

        match path {
            "sessions" => Ok(Target::Sessions),
            "invite" => Ok(Target::Invite),
            "revoke" => params
                .get("link")
                .map(|link| Target::Revoke(link.clone()))
                .ok_or_else(|| reject(StatusCode::BAD_REQUEST, "link is required")),
            "redeemed" => params
                .get("link")
                .map(|link| Target::Redeemed(link.clone()))
                .ok_or_else(|| reject(StatusCode::BAD_REQUEST, "link is required")),
            "devices" => Ok(Target::Devices),
            "harnesses" => Ok(Target::Harnesses),
            "agents" => Ok(Target::Agents),
            "upgrade" => Ok(Target::Upgrade(harness()?)),
            "restart" => Ok(Target::Restart(harness()?)),
            "new" => match (params.get("harness"), params.get("cwd")) {
                (Some(harness), Some(cwd)) => Ok(Target::New {
                    harness: harness.clone(),
                    cwd: PathBuf::from(cwd),
                    config: params
                        .get("config")
                        .and_then(|config| serde_json::from_str(config).ok())
                        .unwrap_or_default(),
                }),
                _ => Err(reject(
                    StatusCode::BAD_REQUEST,
                    "harness and cwd are required",
                )),
            },
            "close" => Ok(Target::Close(key()?)),
            "me" => Ok(Target::Me),
            "version" => Ok(Target::Version),
            "search" => match params.get("q").map(|query| query.trim()) {
                Some(query) if !query.is_empty() => Ok(Target::Search(query.to_owned())),
                _ => Err(reject(StatusCode::BAD_REQUEST, "q is required")),
            },
            "tunnel" => Ok(Target::Tunnel(device()?)),
            "quit" => Ok(Target::Quit),
            "stamp" => Ok(Target::Stamp(key()?)),
            "retitle" => match params.get("title").map(|title| title.trim()) {
                Some(title) if !title.is_empty() => Ok(Target::Retitle(key()?, title.to_owned())),
                _ => Err(reject(StatusCode::BAD_REQUEST, "title is required")),
            },
            "pair" => params
                .get("link")
                .map(|link| Target::Pair(link.clone()))
                .ok_or_else(|| reject(StatusCode::BAD_REQUEST, "link is required")),
            "join" => Ok(Target::Join(roster()?)),
            "sync" => Ok(Target::Sync(roster()?)),
            "trust" => Ok(Target::Trust(device()?)),
            "unpair" => Ok(Target::Unpair(device()?)),
            "rename" => match params.get("name").map(|name| name.trim()) {
                Some(name) if !name.is_empty() => Ok(Target::Rename(device()?, name.to_owned())),
                _ => Err(reject(StatusCode::BAD_REQUEST, "name is required")),
            },
            "session" => Ok(Target::Session {
                key: key()?,
                since: params.get("since").and_then(|value| value.parse().ok()),
            }),
            _ => Err(reject(StatusCode::NOT_FOUND, "no such path")),
        }
    }

    fn caller_id(&self, caller: Caller) -> EndpointId {
        match caller {
            Caller::Local => self.me.id,
            Caller::Peer(id) => id,
        }
    }

    fn invite(&self) -> String {
        let code = uuid::Uuid::new_v4().simple().to_string();
        let mut invites = lock(&self.invites);
        invites.retain(|_, born| born.elapsed() < INVITE_LIFETIME);
        invites.insert(code.clone(), Instant::now());

        self.me().invite_link(&code)
    }

    fn revoke(&self, link: &str) {
        if let Some((_, code)) = atrix_client::invite_code(link) {
            lock(&self.invites).remove(&code);
        }
    }

    fn redeemed(&self, link: &str) -> bool {
        atrix_client::invite_code(link).is_some_and(|(_, code)| lock(&self.redeemed).remove(&code))
    }

    fn redeem(&self, code: &str) -> String {
        match lock(&self.invites).remove(code) {
            Some(born) if born.elapsed() < INVITE_LIFETIME => {
                lock(&self.redeemed).insert(code.to_owned());
                self.me().link()
            }
            _ => DENIED.to_owned(),
        }
    }

    fn pair(self: &Arc<Self>, link: &str) -> anyhow::Result<()> {
        let device = Remote::parse(link).context("not a device link")?;
        if device.id == self.me.id {
            return Ok(());
        }

        let added = {
            let mut roster = lock(&self.roster);
            let added = roster.add(&device);
            if added {
                roster.save();
            }
            added
        };

        if added {
            let host = self.clone();
            tokio::spawn(async move {
                let roster = lock(&host.roster).all();
                match device.join(&roster).await {
                    Ok(theirs) => host.absorb(device.id, &theirs),
                    Err(error) => log::warn!("cannot pair with {}: {error:#}", device.name),
                }
                host.spread();
            });
        }

        Ok(())
    }

    fn join(self: &Arc<Self>, incoming: &[Member]) -> Vec<Member> {
        let roster = {
            let mut roster = lock(&self.roster);
            roster.adopt(incoming);
            roster.save();
            roster.all()
        };
        self.spread();

        roster
    }

    fn sync(self: &Arc<Self>, caller: Caller, incoming: &[Member]) -> Option<Vec<Member>> {
        let from = self.caller_id(caller);
        if !lock(&self.roster).knows(from) {
            return None;
        }

        self.absorb(from, incoming);

        Some(lock(&self.roster).all())
    }

    fn absorb(self: &Arc<Self>, from: EndpointId, incoming: &[Member]) {
        let changed = {
            let mut roster = lock(&self.roster);
            let trusted = roster.trusted(from);
            let changed = roster.merge(incoming, trusted);
            if changed {
                roster.save();
            }
            changed
        };

        if changed {
            self.spread();
        }
    }

    fn trust(self: &Arc<Self>, caller: Caller, id: EndpointId) -> String {
        let changed = {
            let mut roster = lock(&self.roster);
            if !roster.trusted(self.caller_id(caller)) {
                return DENIED.to_owned();
            }
            let changed = roster.trust(id);
            if changed {
                roster.save();
            }
            changed
        };

        if changed {
            self.spread();
        }

        "ok".to_owned()
    }

    fn unpair(self: &Arc<Self>, caller: Caller, id: EndpointId) -> String {
        let removed = {
            let mut roster = lock(&self.roster);
            if id == self.me.id || !roster.trusted(self.caller_id(caller)) {
                return DENIED.to_owned();
            }
            let removed = roster.unpair(id);
            roster.save();
            removed
        };

        if let Some(device) = removed {
            self.send(device);
            self.spread();
        }

        "ok".to_owned()
    }

    fn rename(self: &Arc<Self>, id: EndpointId, name: &str) {
        let changed = {
            let mut roster = lock(&self.roster);
            let changed = roster.rename(id, name);
            if changed {
                roster.save();
            }
            changed
        };

        if changed {
            self.spread();
        }
    }

    fn spread(self: &Arc<Self>) {
        let peers = lock(&self.roster).others();

        for device in peers {
            self.send(device);
        }
    }

    fn send(self: &Arc<Self>, device: Remote) {
        let host = self.clone();
        tokio::spawn(async move {
            let roster = lock(&host.roster).all();
            match device.sync(&roster).await {
                Ok(theirs) => host.absorb(device.id, &theirs),
                Err(error) => log::debug!("cannot sync with {}: {error:#}", device.name),
            }
        });
    }

    async fn search(&self, query: String) -> Vec<Hit> {
        if lock(&self.catalog).is_empty() {
            self.refresh().await;
        }
        let entries: Vec<SessionEntry> = lock(&self.catalog).values().cloned().collect();

        tokio::task::spawn_blocking(move || {
            let files = transcripts();
            let threads = std::thread::available_parallelism().map_or(4, usize::from);
            let chunk = entries.len().div_ceil(threads).max(1);
            let mut hits: Vec<Hit> = std::thread::scope(|scope| {
                let workers: Vec<_> = entries
                    .chunks(chunk)
                    .map(|part| {
                        let files = &files;
                        let query = &query;
                        scope.spawn(move || {
                            part.iter()
                                .filter_map(|entry| {
                                    Some(Hit {
                                        snippet: snippet(files.get(&entry.id)?, query)?,
                                        harness: entry.harness.clone(),
                                        id: entry.id.clone(),
                                    })
                                })
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect();
                workers
                    .into_iter()
                    .flat_map(|worker| worker.join().unwrap_or_default())
                    .collect()
            });
            hits.truncate(SEARCH_LIMIT);

            hits
        })
        .await
        .unwrap_or_default()
    }

    pub async fn stopped(&self) {
        self.stop.notified().await;
    }

    fn quit(&self) {
        let keys: Vec<Key> = lock(&self.attached).keys().cloned().collect();
        for key in &keys {
            self.close(key);
        }
        self.stop.notify_one();
    }

    fn close(&self, key: &Key) {
        let Some((_, task)) = lock(&self.attached).remove(key) else {
            return;
        };

        // on Windows the protocol crate kills only the launcher, so npx leaves the real agent running
        end_agent(&key.1);
        task.abort();
    }

    fn stamp(&self, id: &str) -> String {
        let known = lock(&self.transcripts).get(id).cloned();
        let Some(path) = known.or_else(|| transcript(id)) else {
            return String::new();
        };
        let Ok(meta) = std::fs::metadata(&path) else {
            lock(&self.transcripts).remove(id);
            return String::new();
        };
        lock(&self.transcripts).insert(id.to_owned(), path);

        // loading a session touches its transcript without adding to it, so only growth counts
        meta.len().to_string()
    }

    async fn refresh(&self) -> Vec<SessionEntry> {
        let mut sessions = list_all().await;
        let live = live_sessions();
        sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));

        {
            let attached = lock(&self.attached);
            for entry in &mut sessions {
                entry.open = attached
                    .get(&(entry.harness.clone(), entry.id.clone()))
                    .is_some_and(|(_, task)| !task.is_finished());
                entry.live = live.contains(&entry.id);
            }
        }

        *lock(&self.catalog) = sessions
            .iter()
            .map(|entry| ((entry.harness.clone(), entry.id.clone()), entry.clone()))
            .collect();

        sessions
    }

    async fn attach(&self, key: &Key) -> anyhow::Result<String> {
        let room = match lock(&self.attached).get(key) {
            Some((room, task)) if !task.is_finished() => return Ok(room.clone()),
            Some((room, _)) => room.clone(),
            None => uuid(),
        };

        self.resume(key, room).await
    }

    async fn resume(&self, key: &Key, room: String) -> anyhow::Result<String> {
        let known = lock(&self.catalog).get(key).cloned();
        let entry = match known {
            Some(entry) => entry,
            None => {
                self.refresh().await;
                lock(&self.catalog)
                    .get(key)
                    .cloned()
                    .context("no such session")?
            }
        };

        let task = self
            .launch(
                &room,
                entry.harness,
                entry.cwd,
                Some(SessionId::new(entry.id)),
                Vec::new(),
                oneshot::channel().0,
            )
            .await?;

        lock(&self.attached).insert(key.clone(), (room.clone(), task));

        Ok(room)
    }

    fn running(&self, harness: &str) -> bool {
        lock(&self.attached)
            .iter()
            .any(|(key, (_, task))| key.0 == harness && !task.is_finished())
    }

    fn mark_stale(&self, mut listed: Vec<Installed>) -> Vec<Installed> {
        lock(&self.upgraded).retain(|harness| self.running(harness));
        let upgraded = lock(&self.upgraded);
        for agent in &mut listed {
            agent.stale = upgraded.contains(&agent.harness);
        }

        listed
    }

    async fn upgrade(&self, harness: String) -> anyhow::Result<()> {
        let _installing = self.installing.lock().await;
        let upgraded = tokio::task::spawn_blocking(move || agents::upgrade(&harness)).await??;
        if self.running(upgraded) {
            lock(&self.upgraded).insert(upgraded.to_owned());
        }

        Ok(())
    }

    async fn restart(&self, harness: &str) -> anyhow::Result<()> {
        let running: Vec<(Key, String, JoinHandle<()>)> = {
            let mut attached = lock(&self.attached);
            let keys: Vec<Key> = attached
                .keys()
                .filter(|key| key.0 == harness)
                .cloned()
                .collect();
            keys.into_iter()
                .filter_map(|key| attached.remove(&key).map(|(room, task)| (key, room, task)))
                .collect()
        };

        for (key, room, task) in running {
            end_agent(&key.1);
            task.abort();
            let _ = task.await;
            self.resume(&key, room).await?;
        }
        lock(&self.upgraded).remove(harness);

        Ok(())
    }

    async fn create(
        &self,
        harness: String,
        cwd: PathBuf,
        config: Vec<(String, String)>,
    ) -> anyhow::Result<SessionEntry> {
        anyhow::ensure!(cwd.is_dir(), "{} is not a folder", cwd.display());

        let room = uuid();
        let (started_tx, started) = oneshot::channel();
        let task = self
            .launch(
                &room,
                harness.clone(),
                cwd.clone(),
                None,
                config,
                started_tx,
            )
            .await?;
        let Ok(Ok(id)) = tokio::time::timeout(START_TIMEOUT, started).await else {
            task.abort();
            anyhow::bail!("{harness} did not start a session");
        };

        let entry = SessionEntry {
            harness,
            id: id.0.to_string(),
            cwd,
            title: None,
            updated_at: None,
            open: true,
            live: false,
        };
        let key = (entry.harness.clone(), entry.id.clone());
        lock(&self.catalog).insert(key.clone(), entry.clone());
        lock(&self.attached).insert(key, (room, task));

        Ok(entry)
    }

    async fn launch(
        &self,
        room: &str,
        harness: String,
        cwd: PathBuf,
        session: Option<SessionId>,
        config: Vec<(String, String)>,
        started: oneshot::Sender<SessionId>,
    ) -> anyhow::Result<JoinHandle<()>> {
        let options = attach::Options {
            url: link::room_url(&self.rooms, room),
            owner: Some(self.owner.clone()),
            cwd,
            history: HISTORY,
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
        };
        let (created, _) = tokio_tungstenite::connect_async(&options.url).await?;
        drop(created);

        let transport = attach::spawnable(&attach::find(&harness)?)?;

        Ok(tokio::spawn(async move {
            if let Err(error) = attach::run_reporting(options, harness, transport, started).await {
                log::error!("agent left the room: {error:#}");
            }
        }))
    }
}

fn secret(dir: &Path) -> anyhow::Result<SecretKey> {
    let path = dir.join("key");

    if let Ok(bytes) = std::fs::read(&path)
        && let Ok(bytes) = <[u8; 32]>::try_from(bytes.as_slice())
    {
        return Ok(SecretKey::from_bytes(&bytes));
    }

    let key = SecretKey::generate();
    std::fs::create_dir_all(dir)?;
    std::fs::write(&path, key.to_bytes())?;

    Ok(key)
}

async fn proxy<S: AsyncRead + AsyncWrite + Unpin>(
    client: tokio_tungstenite::WebSocketStream<S>,
    rooms: &str,
    room: &str,
    since: Option<u64>,
) -> anyhow::Result<()> {
    let mut url = link::room_url(rooms, room);
    if let Some(seq) = since {
        url.push_str(&format!("?since={seq}"));
    }

    let (upstream, _) = tokio_tungstenite::connect_async(url).await?;
    let (mut client_tx, mut client_rx) = client.split();
    let (mut room_tx, mut room_rx) = upstream.split();

    loop {
        tokio::select! {
            message = client_rx.next() => match message {
                Some(Ok(message @ Message::Text(_))) => room_tx.send(message).await?,
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
            message = room_rx.next() => match message {
                Some(Ok(message @ Message::Text(_))) => client_tx.send(message).await?,
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
        }
    }

    let _ = room_tx.close().await;
    let _ = client_tx.close().await;

    Ok(())
}

async fn list_all() -> Vec<SessionEntry> {
    let mut seen = Vec::new();
    let mut lists = Vec::new();

    for detected in tackroom::scan(tackroom::HARNESSES.iter()) {
        let id = detected.install.harness.id;
        if seen.contains(&id) || detected.acp_command().is_none() {
            continue;
        }
        seen.push(id);

        let Ok(transport) = attach::spawnable(&detected) else {
            continue;
        };
        lists.push(async move {
            match list(transport).await {
                Ok(sessions) => sessions.into_iter().map(|info| entry(id, info)).collect(),
                Err(error) => {
                    log::warn!("cannot list {id} sessions: {error:#}");
                    Vec::new()
                }
            }
        });
    }

    futures_util::future::join_all(lists)
        .await
        .into_iter()
        .flatten()
        .collect()
}

fn entry(harness: &str, info: SessionInfo) -> SessionEntry {
    SessionEntry {
        harness: harness.to_owned(),
        id: info.session_id.0.to_string(),
        cwd: info.cwd,
        title: info.title,
        updated_at: info.updated_at,
        open: false,
        live: false,
    }
}

async fn retitle(harness: &str, id: &str, title: &str) -> anyhow::Result<()> {
    let transport = attach::spawnable(&attach::find(harness)?)?;
    let request = SetSessionTitleRequest::new(SessionId::new(id), title);

    Client
        .v1()
        .name("atrix")
        .connect_with(transport, async move |cx: ConnectionTo<Agent>| {
            let init = cx
                .send_request(
                    InitializeRequest::new(ProtocolVersion::V1)
                        .client_info(Implementation::new("atrix", env!("CARGO_PKG_VERSION"))),
                )
                .block_task()
                .await?;
            if init.agent_capabilities.session_capabilities.title.is_none() {
                return Err(Error::invalid_request().data("this harness cannot rename sessions"));
            }
            cx.send_request(request).block_task().await?;

            Ok(())
        })
        .await?;

    Ok(())
}

async fn list(transport: DynConnectTo<Client>) -> anyhow::Result<Vec<SessionInfo>> {
    let sessions = Client
        .v1()
        .name("atrix")
        .connect_with(transport, async move |cx: ConnectionTo<Agent>| {
            let init = cx
                .send_request(
                    InitializeRequest::new(ProtocolVersion::V1)
                        .client_info(Implementation::new("atrix", env!("CARGO_PKG_VERSION"))),
                )
                .block_task()
                .await?;
            if init.agent_capabilities.session_capabilities.list.is_none() {
                return Err(Error::invalid_request().data("this harness cannot list its sessions"));
            }

            let mut sessions = Vec::new();
            let mut cursor = None;
            loop {
                let page = cx
                    .send_request(ListSessionsRequest::new().cursor(cursor))
                    .block_task()
                    .await?;
                sessions.extend(page.sessions);
                match page.next_cursor {
                    Some(next) => cursor = Some(next),
                    None => break,
                }
            }

            Ok(sessions)
        })
        .await?;

    Ok(sessions)
}

fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn reject(status: StatusCode, reason: &str) -> ErrorResponse {
    let mut response = ErrorResponse::new(Some(reason.to_owned()));
    *response.status_mut() = status;

    response
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn transcripts() -> HashMap<String, PathBuf> {
    let mut files = HashMap::new();
    let Some(home) = std::env::home_dir() else {
        return files;
    };

    collect(&home.join(".claude").join("projects"), 1, &mut files);
    collect(&home.join(".codex").join("sessions"), 3, &mut files);

    files
}

fn collect(dir: &Path, depth: usize, files: &mut HashMap<String, PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    for path in entries.flatten().map(|entry| entry.path()) {
        if path.is_dir() {
            if depth > 0 {
                collect(&path, depth - 1, files);
            }
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if path.extension().is_some_and(|ext| ext == "jsonl") {
            let id = stem.rsplit_once("rollout-").map_or(stem, |(_, rest)| rest);
            let id = id.get(id.len().saturating_sub(36)..).unwrap_or(id);
            files.insert(id.to_owned(), path.clone());
        }
    }
}

fn snippet(path: &Path, query: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let lowered = query.to_ascii_lowercase();
    let holds = |text: &str| text.contains(query) || text.to_ascii_lowercase().contains(&lowered);
    if !holds(&text) {
        return None;
    }

    text.lines()
        .filter(|line| holds(line))
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find_map(|value| quote(&value, query))
}

fn quote(value: &serde_json::Value, query: &str) -> Option<String> {
    match value {
        serde_json::Value::Object(map) => {
            if map.get("type").and_then(|kind| kind.as_str()) == Some("tool_result") {
                return None;
            }
            map.iter().find_map(|(key, value)| match value {
                serde_json::Value::String(text) if key == "text" || key == "content" => {
                    around(text, query)
                }
                _ => quote(value, query),
            })
        }
        serde_json::Value::Array(items) => items.iter().find_map(|item| quote(item, query)),
        _ => None,
    }
}

fn around(text: &str, query: &str) -> Option<String> {
    let found = find_all(text, query).into_iter().next()?;
    let start = text[..found.start]
        .char_indices()
        .rev()
        .nth(SNIPPET_BEFORE)
        .map_or(0, |(at, _)| at);
    let end = text[found.end..]
        .char_indices()
        .nth(SNIPPET_AFTER)
        .map_or(text.len(), |(at, _)| found.end + at);
    let window = text[start..end].replace("\\n", " ");
    let mut words: Vec<&str> = window.split_whitespace().collect();
    let partial = |word: &str| find_all(word, query).is_empty();
    if start > 0 && words.len() > 1 && partial(words[0]) {
        words[0] = "…";
    }
    let last = words.len().saturating_sub(1);
    if end < text.len() && last > 0 && partial(words[last]) {
        words[last] = "…";
    }

    Some(words.join(" "))
}

fn transcript(id: &str) -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    let name = format!("{id}.jsonl");

    find(&home.join(".claude").join("projects"), &name, 1)
        .or_else(|| find(&home.join(".codex").join("sessions"), &name, 3))
}

fn find(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    let entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .collect();

    entries
        .iter()
        .find(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|file| file.to_str())
                    .is_some_and(|file| file.ends_with(name))
        })
        .cloned()
        .or_else(|| {
            (depth > 0)
                .then(|| {
                    entries
                        .iter()
                        .filter(|path| path.is_dir())
                        .find_map(|path| find(path, name, depth - 1))
                })
                .flatten()
        })
}

fn live_sessions() -> HashSet<String> {
    let Some(home) = std::env::home_dir() else {
        return HashSet::new();
    };

    let mut live = claude_live(&home.join(".claude").join("sessions"));
    live.extend(codex_live(&home.join(".codex").join("thread-writer-locks")));

    live
}

fn claude_records(dir: &Path) -> Vec<(sysinfo::Pid, String)> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .filter_map(|path| std::fs::read(path).ok())
        .filter_map(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .filter_map(|record| {
            let pid = u32::try_from(record["pid"].as_u64()?).ok()?;
            let id = record["sessionId"].as_str()?.to_owned();

            Some((sysinfo::Pid::from_u32(pid), id))
        })
        .collect()
}

fn claude_live(dir: &Path) -> HashSet<String> {
    let records = claude_records(dir);
    let pids: Vec<sysinfo::Pid> = records.iter().map(|(pid, _)| *pid).collect();
    let Ok(mut system) = sysinfo::System::new() else {
        return HashSet::new();
    };
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&pids),
        true,
        sysinfo::ProcessRefreshKind::nothing(),
    );

    records
        .into_iter()
        .filter(|(pid, _)| system.process(*pid).is_some())
        .map(|(_, id)| id)
        .collect()
}

fn end_agent(session: &str) {
    let Some(home) = std::env::home_dir() else {
        return;
    };
    let agents: Vec<sysinfo::Pid> = claude_records(&home.join(".claude").join("sessions"))
        .into_iter()
        .filter(|(_, id)| id == session)
        .map(|(pid, _)| pid)
        .collect();
    if agents.is_empty() {
        return;
    }

    let Ok(mut system) = sysinfo::System::new() else {
        return;
    };
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::All,
        true,
        sysinfo::ProcessRefreshKind::nothing(),
    );

    let me = sysinfo::Pid::from_u32(std::process::id());
    for agent in agents {
        let Some(root) = ancestors(&system, agent)
            .take_while(|pid| *pid != me)
            .last()
        else {
            continue;
        };
        if !ancestors(&system, root).any(|pid| pid == me) {
            continue;
        }

        for process in system.processes().values() {
            if ancestors(&system, process.pid()).any(|pid| pid == root) {
                process.kill();
            }
        }
    }
}

fn ancestors(system: &sysinfo::System, pid: sysinfo::Pid) -> impl Iterator<Item = sysinfo::Pid> {
    std::iter::successors(Some(pid), |pid| system.process(*pid)?.parent()).take(32)
}

fn codex_live(dir: &Path) -> HashSet<String> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| held(path))
        .filter_map(|path| {
            let id = path.file_name()?.to_str()?.strip_suffix(".lock")?;

            (!id.starts_with('.')).then(|| id.to_owned())
        })
        .collect()
}

fn held(path: &Path) -> bool {
    match File::options().read(true).write(true).open(path) {
        Ok(file) => matches!(file.try_lock(), Err(TryLockError::WouldBlock)),
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}
