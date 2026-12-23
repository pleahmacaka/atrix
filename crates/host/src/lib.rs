mod agents;
mod assets;
mod bot;
mod chosen;
mod claude;
mod configs;
mod corpus;
mod excerpt;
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
mod rest;
mod rooms;
mod roster;
mod search;
mod sessions;
mod speech;
mod subagents;
mod tail;
mod weave;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use anyhow::Context;
use atrix_client::{
    DENIED, FAILED, Hit, INVITE_LIFETIME, Member, Remote, SAME, SessionEntry, UNPAIRED,
};
use atrix_client::{disk, replica};
use futures_util::SinkExt;
use iroh::endpoint::{Connection, presets};
use iroh::{Endpoint, EndpointId};
use percent_encoding::percent_decode_str;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::runtime::Handle;
use tokio::sync::Notify;
use tokio::task::{block_in_place, spawn_blocking};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;

use crate::roster::Roster;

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
    rooms: rooms::Rooms,
    gates: rooms::Gates,
    catalog: Mutex<HashMap<Key, SessionEntry>>,
    attached: Mutex<HashMap<Key, (String, rest::Agent)>>,
    seats: Mutex<HashMap<String, usize>>,
    cancels: Mutex<HashMap<String, Arc<Notify>>>,
    roster: Mutex<Roster>,
    invites: Mutex<HashMap<String, Instant>>,
    admitted: Mutex<HashMap<EndpointId, Instant>>,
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
    Attached,
    Session {
        key: Key,
        since: Option<u64>,
        mcp: Option<bool>,
        lazy: bool,
    },
    Wake(Key),
    Close(Key),
    Cancel(Key),
    Stamp(Key),
    Said(Key, u64),
    Latest(Key),
    Status(Key),
    Entry(Key),
    Retitle(Key, String),
    Devices,
    Pair(String),
    Invite,
    Revoke(String),
    Redeemed(String),
    Redeem(String, Option<String>),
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
    Subagent(Key, String, String, bool),
    Speech,
    Transcribe(speech::Request),
    Profile(profiles::Request),
    Notes(notes::Request),
    Asset(assets::Request),
    Bot(bot::Request),
    Quit,
}

pub async fn start(config: Config) -> anyhow::Result<Arc<Host>> {
    let gateway = TcpListener::bind(("127.0.0.1", config.port))
        .await
        .with_context(|| format!("cannot listen on port {}", config.port))?;
    let endpoint = Endpoint::builder(presets::N0)
        .transport_config(atrix_client::transport())
        .secret_key(disk::secret(&config.dir)?)
        .alpns(atrix_client::wire::protocols())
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
    extensions::clear_stages(&config.dir);
    harness::restore(&config.dir);
    bot::seed(&config.dir, &me.id.to_string(), &me.name);
    let host = Arc::new(Host {
        roster: Mutex::new(Roster::load(&config.dir, &me)?),
        me,
        version: config.version,
        stop: Notify::new(),
        owner: config.owner,
        rooms: rooms::Rooms::default(),
        gates: rooms::Gates::default(),
        catalog: Mutex::new(HashMap::new()),
        attached: Mutex::new(HashMap::new()),
        seats: Mutex::new(HashMap::new()),
        cancels: Mutex::new(HashMap::new()),
        invites: Mutex::new(HashMap::new()),
        admitted: Mutex::new(HashMap::new()),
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
                    // the endpoint's own address probes end here too, as late packets that nobody can decrypt
                    Err(error) => log::debug!("peer could not connect: {error:#}"),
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

    let first = host.clone();
    tokio::spawn(async move {
        let _ = spawn_blocking(agents::launchable).await;
        first.refresh(None).await
    });
    host.spread();
    host.replicate();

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
        let id = connection.remote_id();
        let caller = Caller::Peer(id);
        let mut changes = lock(&self.roster).changes.subscribe();
        let mut stale = atrix_client::stale();
        let mut paired = false;

        loop {
            let knows = lock(&self.roster).knows(id);
            if paired && !knows {
                connection.close(0u32.into(), UNPAIRED.as_bytes());
                return;
            }
            paired = knows;

            let opened = tokio::select! {
                opened = connection.accept_bi() => opened,
                _ = changes.changed() => continue,
                Ok(gone) = stale.recv() => {
                    if gone == id {
                        connection.close(0u32.into(), b"stale path");
                        return;
                    }
                    continue;
                }
            };
            let Ok((send, recv)) = opened else {
                return;
            };
            let host = self.clone();
            let mut stream = atrix_client::wire::answering(&connection, send, recv);
            tokio::spawn(async move {
                if let Err(error) = host.handle(&mut stream, caller).await {
                    log::warn!("peer connection ended: {error:#}");
                }
                // without the end mark of the packed stream the other side drops the last part of a long answer
                let _ = stream.shutdown().await;
            });
        }
    }

    async fn handle<S>(self: Arc<Self>, stream: S, caller: Caller) -> anyhow::Result<()>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let local = matches!(caller, Caller::Local);
        let mut target = None;
        let mut known = None;
        let mut room = String::new();
        let mut ws =
            tokio_tungstenite::accept_hdr_async(stream, |request: &Request, response: Response| {
                let params = params(request);
                let path = request.uri().path().trim_matches('/');
                self.admit(caller, path)?;
                let wanted = self.target(path, &params)?;
                known = params.get("known").cloned();
                if let Target::Session { key, mcp, lazy, .. } = &wanted {
                    // clients retry a dropped session forever, only a refused handshake shows them the error
                    let attach = self.attach(key, mcp.filter(|_| local), *lazy);
                    room =
                        block_in_place(|| Handle::current().block_on(attach)).map_err(|error| {
                            log::warn!("cannot open {} session {}: {error:#}", key.0, key.1);
                            reject(StatusCode::BAD_GATEWAY, &format!("{error:#}"))
                        })?;
                }
                target = Some(wanted);

                Ok(response)
            })
            .await?;

        let answer = match target {
            Some(Target::Session { key, since, .. }) => {
                let name = room.rsplit('/').next().unwrap_or_default();
                let _seat = self.seat(name);
                return proxy::proxy(ws, &self, &key, &room, since).await;
            }
            Some(Target::Wake(key)) => done(self.rouse(&key).await),
            Some(Target::Sessions) => serde_json::to_string(&self.refresh(None).await)?,
            Some(Target::Attached) => serde_json::to_string(&self.attached())?,
            Some(Target::Devices) => serde_json::to_string(&lock(&self.roster).present())?,
            Some(Target::Pair(link)) if self.privileged(caller) => done(self.pair(&link).await),
            Some(Target::Pair(_)) => DENIED.to_owned(),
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
            Some(Target::Redeem(code, guest)) => self.redeem(caller, &code, guest.as_deref()),
            Some(Target::Join(incoming)) => match self.join(caller, &incoming) {
                Some(roster) => serde_json::to_string(&roster)?,
                None => DENIED.to_owned(),
            },
            Some(Target::Sync(incoming)) => match self.sync(caller, &incoming) {
                Some(roster) => serde_json::to_string(&roster)?,
                None => DENIED.to_owned(),
            },
            Some(Target::Trust(id)) => self.trust(caller, id),
            Some(Target::Unpair(id)) => self.unpair(caller, id),
            Some(Target::Rename(id, name)) => self.rename(caller, id, &name),
            Some(Target::Close(key)) => {
                self.shut(&key).await?;
                "ok".to_owned()
            }
            Some(Target::Cancel(key)) => self.cancel(caller, &key),
            Some(Target::Stamp(key)) => self.stamp(&key).await,
            Some(Target::Said(key, reach)) => serde_json::to_string(&self.said(&key, reach).await)?,
            Some(Target::Latest(key)) => serde_json::to_string(&self.latest(&key).await)?,
            Some(Target::Status(key)) => serde_json::to_string(&self.status(&key))?,
            Some(Target::Entry(key)) => serde_json::to_string(&self.single(&key).await)?,
            Some(Target::Retitle((harness, id), title)) => {
                done(harness::retitle(&harness, &id, &title).await)
            }
            Some(Target::Harnesses) => {
                serde_json::to_string(&spawn_blocking(agents::harnesses).await?)?
            }
            Some(Target::Agents) => {
                let listed = spawn_blocking(agents::agents).await?;
                serde_json::to_string(&self.mark_stale(listed))?
            }
            Some(Target::Upgrade(harness)) => match caller {
                Caller::Local => done(self.upgrade(harness).await),
                Caller::Peer(_) => DENIED.to_owned(),
            },
            Some(Target::Restart(harness)) => match caller {
                Caller::Local => done(self.restart(&harness).await),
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
                Err(error) => format!("{FAILED}{error:#}"),
            },
            Some(Target::Remote(request)) if local => self.remotes.serve(request, &mut ws).await?,
            Some(Target::Remote(_)) => DENIED.to_owned(),
            Some(Target::Search(query)) => serde_json::to_string(&self.search(query).await)?,
            Some(Target::Subagent(key, agent, hint, brief)) => {
                self.subagent(key, agent, hint, brief).await?
            }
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
                    self.quit().await;
                    "ok".to_owned()
                }
                Caller::Peer(_) => DENIED.to_owned(),
            },
            None => return Ok(()),
        };

        let answer = match known {
            Some(known) if known == replica::hash(&answer) => SAME.to_owned(),
            _ => answer,
        };
        ws.send(Message::text(answer)).await?;
        ws.close(None).await?;

        Ok(())
    }

    fn admit(&self, caller: Caller, path: &str) -> Result<(), ErrorResponse> {
        match caller {
            Caller::Peer(id)
                if !matches!(path, "redeem" | "join") && !lock(&self.roster).knows(id) =>
            {
                Err(reject(StatusCode::FORBIDDEN, UNPAIRED))
            }
            _ => Ok(()),
        }
    }

    fn target(
        &self,
        path: &str,
        params: &HashMap<String, String>,
    ) -> Result<Target, ErrorResponse> {
        if path == "redeem" {
            return params
                .get("code")
                .map(|code| Target::Redeem(code.clone(), params.get("guest").cloned()))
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
            "attached" => Ok(Target::Attached),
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
            p if p.starts_with("profile") => profiles::request(p, params).map(Target::Profile),
            p if p.starts_with("replica") => notes::request(p, params).map(Target::Notes),
            p if p.starts_with("asset") => assets::request(p, params).map(Target::Asset),
            p if p.starts_with("bot") => bot::request(p, params).map(Target::Bot),
            p if p.starts_with("remote") => remote::request(p, params).map(Target::Remote),
            "stamp" => Ok(Target::Stamp(key()?)),
            "latest" => Ok(Target::Latest(key()?)),
            "status" => Ok(Target::Status(key()?)),
            "entry" => Ok(Target::Entry(key()?)),
            "said" => Ok(Target::Said(
                key()?,
                params
                    .get("reach")
                    .and_then(|reach| reach.parse().ok())
                    .unwrap_or(u64::MAX),
            )),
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
                lazy: params.contains_key("lazy"),
            }),
            "wake" => Ok(Target::Wake(key()?)),
            "subagent" => {
                let param = |name: &str| params.get(name).cloned().unwrap_or_default();

                Ok(Target::Subagent(
                    key()?,
                    param("agent"),
                    param("hint"),
                    params.contains_key("brief"),
                ))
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

    async fn search(&self, query: String) -> Vec<Hit> {
        if lock(&self.catalog).is_empty() {
            self.refresh(None).await;
        }
        let entries: Vec<SessionEntry> = lock(&self.catalog).values().cloned().collect();

        search::run(entries, query).await
    }

    pub async fn stopped(&self) {
        self.stop.notified().await;
        atrix_client::leave().await;
    }
}

fn params(request: &Request) -> HashMap<String, String> {
    request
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
        .collect()
}

fn done(result: anyhow::Result<()>) -> String {
    match result {
        Ok(()) => "ok".to_owned(),
        Err(error) => format!("{FAILED}{error:#}"),
    }
}

fn reject(status: StatusCode, reason: &str) -> ErrorResponse {
    let mut response = ErrorResponse::new(Some(reason.to_owned()));
    *response.status_mut() = status;

    response
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
