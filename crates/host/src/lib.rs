mod agents;
mod assets;
mod bot;
mod chosen;
mod configs;
mod corpus;
mod extensions;
mod harness;
mod live;
mod mirror;
mod notes;
mod outside;
mod pairing;
mod profiles;
mod proxy;
mod remote;
mod roster;
mod search;
mod speech;
mod subagents;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use acp_room::attach;
use acp_room::link;
use agent_client_protocol::v1::schema::{
    EnvVariable, McpServer, McpServerStdio, SessionConfigId, SessionConfigOptionValue, SessionId,
};
use anyhow::Context;
use atrix_client::remote::Workspace;
use atrix_client::{
    ALPN, Agent as Installed, DENIED, Hit, INVITE_LIFETIME, Member, Remote, SessionEntry,
};
use futures_util::SinkExt;
use iroh::endpoint::{Connection, presets};
use iroh::{Endpoint, EndpointId};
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
    pub speech: Option<Arc<dyn Recognizer>>,
}

pub use outside::keep as keep_global_mcp;
pub use remote::FLAG as REMOTE_MCP_FLAG;
pub use speech::Recognizer;

pub struct Host {
    me: Remote,
    version: String,
    stop: Notify,
    owner: String,
    rooms: String,
    catalog: Mutex<HashMap<Key, SessionEntry>>,
    attached: Mutex<HashMap<Key, (String, JoinHandle<()>)>>,
    cancels: Mutex<HashMap<String, Arc<Notify>>>,
    roster: Mutex<Roster>,
    invites: Mutex<HashMap<String, Instant>>,
    redeemed: Mutex<HashSet<String>>,
    transcripts: Mutex<HashMap<String, PathBuf>>,
    upgraded: Mutex<HashSet<String>>,
    installing: tokio::sync::Mutex<()>,
    channels: Mutex<HashSet<Key>>,
    chosen: Mutex<chosen::Chosen>,
    speech: speech::Speech,
    remotes: remote::Remotes,
    dir: PathBuf,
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
        mcp: Option<bool>,
    },
    Close(Key),
    Cancel(Key),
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
    Config(String),
    ConfigSave(String, String),
    New {
        harness: String,
        cwd: PathBuf,
        config: Vec<(String, String)>,
        mcp: bool,
        remote: Option<String>,
    },
    Remote(remote::Request),
    Me,
    Room(String),
    Version,
    Search(String),
    Tunnel(EndpointId),
    Subagent(Key, String, String),
    Speech,
    Transcribe(speech::Request),
    Profile(profiles::Request),
    Notes(notes::Request),
    Asset(assets::Request),
    Bot(bot::Request),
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
        .secret_key(roster::secret(&config.dir)?)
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
    profiles::init(&config.dir);
    bot::seed(&config.dir, &me.id.to_string(), &me.name);
    let host = Arc::new(Host {
        roster: Mutex::new(Roster::load(&config.dir, &me)),
        me,
        version: config.version,
        stop: Notify::new(),
        owner: config.owner,
        rooms,
        catalog: Mutex::new(HashMap::new()),
        attached: Mutex::new(HashMap::new()),
        cancels: Mutex::new(HashMap::new()),
        invites: Mutex::new(HashMap::new()),
        redeemed: Mutex::new(HashSet::new()),
        transcripts: Mutex::new(HashMap::new()),
        upgraded: Mutex::new(HashSet::new()),
        installing: tokio::sync::Mutex::new(()),
        channels: Mutex::new(HashSet::new()),
        chosen: Mutex::new(chosen::Chosen::load(&config.dir)),
        speech: speech::Speech::new(config.speech, &config.dir),
        remotes: remote::Remotes::new(&config.dir),
        dir: config.dir.clone(),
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
    host.replicate();
    search::warm_later();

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
        let local = matches!(caller, Caller::Local);

        let answer = match target {
            Some(Target::Session { key, since, mcp }) => {
                let room = self.attach(&key, mcp.filter(|_| local)).await?;
                let observe = |frame: &str| lock(&self.chosen).observe(&key.0, &key.1, frame);
                return proxy::proxy(ws, &self.rooms, &room, since, observe).await;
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
            Some(Target::Cancel(key)) => self.cancel(caller, &key),
            Some(Target::Stamp((_, id))) => self.stamp(&id),
            Some(Target::Retitle((harness, id), title)) => {
                match harness::retitle(&harness, &id, &title).await {
                    Ok(()) => "ok".to_owned(),
                    Err(error) => format!("{}{error:#}", atrix_client::FAILED),
                }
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
            Some(Target::Profile(request)) => self.profile(request, caller).await?,
            Some(Target::Notes(request)) => self.notes(request, caller, &mut ws).await?,
            Some(Target::Asset(request)) => self.asset(request, caller).await?,
            Some(Target::Bot(request)) => self.bot(request, caller).await,
            Some(Target::Config(h)) if self.configurable(caller, &h) => configs::list(h).await?,
            Some(Target::ConfigSave(harness, path)) if self.configurable(caller, &harness) => {
                configs::save(&mut ws, harness, path).await?
            }
            Some(Target::Config(_) | Target::ConfigSave(..)) => DENIED.to_owned(),
            Some(Target::New {
                harness,
                cwd,
                config,
                mcp,
                remote,
            }) => match self
                .create(harness, cwd, config, mcp && local, remote)
                .await
            {
                Ok(entry) => serde_json::to_string(&entry)?,
                Err(error) => format!("{}{error:#}", atrix_client::FAILED),
            },
            Some(Target::Remote(request)) if local => self.remotes.serve(request, &mut ws).await?,
            Some(Target::Remote(_)) => DENIED.to_owned(),
            Some(Target::Search(query)) => serde_json::to_string(&self.search(query).await)?,
            Some(Target::Subagent(key, agent, hint)) => subagents::serve(key, agent, hint).await?,
            Some(Target::Me) => match caller {
                Caller::Local => {
                    serde_json::json!({ "link": self.me().link(), "version": self.version })
                        .to_string()
                }
                Caller::Peer(_) => DENIED.to_owned(),
            },
            Some(Target::Room(room)) => match caller {
                Caller::Local => serde_json::to_string(&self.room(&room))?,
                Caller::Peer(_) => DENIED.to_owned(),
            },
            Some(Target::Version) => self.version.clone(),
            Some(Target::Speech) => serde_json::to_string(&self.speech.load(self.hears(caller)))?,
            Some(Target::Transcribe(request)) if self.hears(caller) => {
                self.speech.serve(&mut ws, request).await?
            }
            Some(Target::Transcribe(_)) => DENIED.to_owned(),
            Some(Target::Tunnel(id)) => match caller {
                Caller::Local => atrix_client::tunnel(id).await?.to_string(),
                Caller::Peer(_) => DENIED.to_owned(),
            },
            Some(Target::Quit) => match caller {
                Caller::Local => {
                    self.remotes.manager.close_all().await;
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
        let mcp = params.get("mcp").map(|value| value == "1");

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
            "config" => Ok(Target::Config(harness()?)),
            "config_save" => match params.get("path") {
                Some(path) => Ok(Target::ConfigSave(harness()?, path.clone())),
                None => Err(reject(StatusCode::BAD_REQUEST, "path is required")),
            },
            "new" => match (params.get("harness"), params.get("cwd")) {
                (Some(harness), Some(cwd)) => Ok(Target::New {
                    harness: harness.clone(),
                    cwd: PathBuf::from(cwd),
                    config: params
                        .get("config")
                        .and_then(|config| serde_json::from_str(config).ok())
                        .unwrap_or_default(),
                    mcp: mcp == Some(true),
                    remote: params.get("remote").cloned(),
                }),
                _ => Err(reject(
                    StatusCode::BAD_REQUEST,
                    "harness and cwd are required",
                )),
            },
            "close" => Ok(Target::Close(key()?)),
            "cancel" => Ok(Target::Cancel(key()?)),
            "me" => Ok(Target::Me),
            "room" => params
                .get("room")
                .map(|room| Target::Room(room.clone()))
                .ok_or_else(|| reject(StatusCode::BAD_REQUEST, "room is required")),
            "version" => Ok(Target::Version),
            "search" => match params.get("q").map(|query| query.trim()) {
                Some(query) if !query.is_empty() => Ok(Target::Search(query.to_owned())),
                _ => Err(reject(StatusCode::BAD_REQUEST, "q is required")),
            },
            "tunnel" => Ok(Target::Tunnel(device()?)),
            "speech" => Ok(Target::Speech),
            "transcribe" => Ok(Target::Transcribe(speech::Request {
                rate: params.get("rate").and_then(|rate| rate.parse().ok()),
                language: params.get("language").cloned(),
                live: params.get("live").is_some_and(|live| live == "1"),
            })),
            "quit" => Ok(Target::Quit),
            p if p.starts_with("profile") => profiles::request(p, &params).map(Target::Profile),
            p if p.starts_with("replica") => notes::request(p, &params).map(Target::Notes),
            p if p.starts_with("asset") => assets::request(p, &params).map(Target::Asset),
            p if p.starts_with("bot") => bot::request(p, &params).map(Target::Bot),
            p if p.starts_with("remote") => remote::request(p, &params).map(Target::Remote),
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
                mcp,
            }),
            "subagent" => {
                let param = |name: &str| params.get(name).cloned().unwrap_or_default();

                Ok(Target::Subagent(key()?, param("agent"), param("hint")))
            }
            _ => Err(reject(StatusCode::NOT_FOUND, "no such path")),
        }
    }

    fn privileged(&self, caller: Caller) -> bool {
        matches!(caller, Caller::Local) || lock(&self.roster).trusted(self.caller_id(caller))
    }

    fn hears(&self, caller: Caller) -> bool {
        match caller {
            Caller::Local => true,
            Caller::Peer(_) => self.speech.shared() && self.privileged(caller),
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

    async fn search(&self, query: String) -> Vec<Hit> {
        if lock(&self.catalog).is_empty() {
            self.refresh().await;
        }
        let entries: Vec<SessionEntry> = lock(&self.catalog).values().cloned().collect();

        tokio::task::spawn_blocking(move || search::hits(&entries, &query))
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
        let Some((room, task)) = lock(&self.attached).remove(key) else {
            return;
        };
        self.remotes.forget(&room);

        // on Windows the protocol crate kills only the launcher, so npx leaves the real agent running
        live::end_agent(&key.1);
        task.abort();
    }

    fn cancel(&self, caller: Caller, key: &Key) -> String {
        if !lock(&self.roster).trusted(self.caller_id(caller)) {
            return DENIED.to_owned();
        }
        let room = lock(&self.attached)
            .get(key)
            .filter(|(_, task)| !task.is_finished())
            .map(|(room, _)| room.clone());
        if let Some(cancel) = room.and_then(|room| lock(&self.cancels).get(&room).cloned()) {
            cancel.notify_one();
        }

        "ok".to_owned()
    }

    fn stamp(&self, id: &str) -> String {
        let known = lock(&self.transcripts).get(id).cloned();
        let Some(path) = known.or_else(|| search::transcript(id)) else {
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
        let mut sessions = harness::list_all().await;
        let live = live::live_sessions();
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
        self.remotes.tag(&mut sessions).await;

        *lock(&self.catalog) = sessions
            .iter()
            .map(|entry| ((entry.harness.clone(), entry.id.clone()), entry.clone()))
            .collect();

        sessions
    }

    async fn attach(&self, key: &Key, mcp: Option<bool>) -> anyhow::Result<String> {
        match mcp {
            Some(true) => lock(&self.channels).insert(key.clone()),
            Some(false) => lock(&self.channels).remove(key),
            None => false,
        };
        let room = match lock(&self.attached).get(key) {
            Some((room, task)) if !task.is_finished() => return Ok(room.clone()),
            Some((room, _)) => room.clone(),
            None => uuid(),
        };

        self.resume(key, room).await
    }

    async fn resume(&self, key: &Key, room: String) -> anyhow::Result<String> {
        let known = lock(&self.catalog).get(key).cloned();
        let mut entry = match known {
            Some(entry) => entry,
            None => {
                self.refresh().await;
                lock(&self.catalog)
                    .get(key)
                    .cloned()
                    .context("no such session")?
            }
        };
        if live::foreign(&entry.id)
            && let Some(transcript) = search::transcript(&entry.id)
        {
            let mirror = mirror::Mirror {
                url: link::room_url(&self.rooms, &room),
                owner: self.owner.clone(),
                harness: entry.harness.clone(),
                session: entry.id.clone(),
                transcript,
            };
            let task = tokio::spawn(async move {
                if let Err(error) = mirror::run(mirror).await {
                    log::warn!("cannot mirror the session: {error:#}");
                }
            });
            lock(&self.attached).insert(key.clone(), (room.clone(), task));

            return Ok(room);
        }

        let mcp = bot::claim(&self.dir, &mut entry) || lock(&self.channels).contains(key);
        let session = Some(SessionId::new(entry.id));
        let config = lock(&self.chosen).get(&key.0, &key.1);
        let mut options = self.options(&room, &entry.harness, entry.cwd, session, config, mcp);
        if let Some(workspace) = self.remotes.of(&options.cwd) {
            self.prepare_remote(&mut options, &workspace, &entry.harness, &room)
                .await?;
        }
        let task = self
            .launch(entry.harness, options, oneshot::channel().0)
            .await?;

        lock(&self.attached).insert(key.clone(), (room.clone(), task));

        Ok(room)
    }

    fn room(&self, room: &str) -> Option<Key> {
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
            live::end_agent(&key.1);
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
        let (started_tx, started) = oneshot::channel();
        let mut options = self.options(&room, &harness, cwd, None, config, mcp);
        if let Some(workspace) = &workspace {
            self.prepare_remote(&mut options, workspace, &harness, &room)
                .await?;
        }
        let cwd = options.cwd.clone();
        let task = self.launch(harness.clone(), options, started_tx).await?;
        let Ok(Ok(id)) = tokio::time::timeout(START_TIMEOUT, started).await else {
            task.abort();
            anyhow::bail!("{harness} did not start a session");
        };
        harness::forget(&harness);

        let embeds = lock(&self.catalog)
            .values()
            .any(|known| known.harness == harness && known.embeds);
        let entry = SessionEntry {
            harness,
            id: id.0.to_string(),
            cwd,
            title: None,
            updated_at: None,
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
        let key = (entry.harness.clone(), entry.id.clone());
        if mcp {
            lock(&self.channels).insert(key.clone());
        }
        lock(&self.catalog).insert(key.clone(), entry.clone());
        lock(&self.attached).insert(key, (room, task));

        Ok(entry)
    }

    fn options(
        &self,
        room: &str,
        harness: &str,
        cwd: PathBuf,
        session: Option<SessionId>,
        config: Vec<(String, String)>,
        mcp: bool,
    ) -> attach::Options {
        attach::Options {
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
            mcp_servers: extensions::servers(
                &self.dir,
                harness,
                self.atrix_server(mcp, harness, room),
            ),
            additional_directories: extensions::mount(&self.dir, harness),
            meta: None,
            system_prompt: None,
            intro: setting(&self.dir, "intro"),
            cancel: lock(&self.cancels)
                .entry(room.to_owned())
                .or_default()
                .clone(),
        }
    }

    async fn launch(
        &self,
        harness: String,
        options: attach::Options,
        started: oneshot::Sender<SessionId>,
    ) -> anyhow::Result<JoinHandle<()>> {
        let (created, _) = tokio_tungstenite::connect_async(&options.url).await?;
        drop(created);

        let mut detected = profiles::detect(&harness)?;
        self.remotes.dress(&mut detected, &options.url);
        let transport = attach::spawnable(&detected)?;

        Ok(tokio::spawn(async move {
            if let Err(error) = attach::run_reporting(options, harness, transport, started).await {
                log::error!("agent left the room: {error:#}");
            }
        }))
    }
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

fn reject(status: StatusCode, reason: &str) -> ErrorResponse {
    let mut response = ErrorResponse::new(Some(reason.to_owned()));
    *response.status_mut() = status;

    response
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
