use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use atrix_client::bot::CHANNELS;
use atrix_client::replica::{self, Manifest, SHELVES, Shelf};
use atrix_client::{DENIED, FAILED};
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use iroh::EndpointId;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Notify;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::ErrorResponse;
use tokio_tungstenite::tungstenite::http::StatusCode;

use crate::{Caller, Host, lock, reject};

const EVERY: Duration = Duration::from_secs(5);

const SYNC_LIMIT: Duration = Duration::from_secs(120);

const ASK_LIMIT: Duration = Duration::from_secs(15);

const RETRY: Duration = Duration::from_secs(60);

const REST: Duration = Duration::from_secs(60);

// 5 s doubled this often is 80 s between two calls to a device that is off
const MISSES: u32 = 4;

type Settled = HashMap<(&'static str, EndpointId), Slot>;

struct Slot {
    pair: (u64, u64),
    again: Option<Instant>,
    confirmed: Option<Instant>,
}

impl Slot {
    fn quiet(&self) -> bool {
        self.again.is_none_or(|again| Instant::now() < again)
    }

    // a push that met a conflict looks settled too, so only an answer that matched it counts
    fn rests(&self, mine: u64) -> bool {
        let confirmed = self.confirmed.is_some_and(|at| at.elapsed() < REST);

        confirmed && self.pair.0 == mine && self.quiet()
    }
}

static WAKE: Notify = Notify::const_new();

static AWAY: LazyLock<Mutex<HashMap<EndpointId, (u32, Instant)>>> = LazyLock::new(Mutex::default);

static HEARD: LazyLock<Mutex<HashMap<EndpointId, Instant>>> = LazyLock::new(Mutex::default);

pub(crate) struct Request {
    shelf: &'static Shelf,
    action: Action,
}

enum Action {
    Manifest,
    Read(String),
    Write(String, Option<String>),
    Save(String, String, Option<String>),
    Bury(String, String, i64),
    Mourn(String, i64),
}

impl Action {
    fn sends(&self) -> bool {
        matches!(self, Self::Write(..) | Self::Save(..))
    }

    fn buries(&self) -> bool {
        matches!(self, Self::Bury(..) | Self::Mourn(..))
    }
}

pub(crate) fn request(
    path: &str,
    params: &HashMap<String, String>,
) -> Result<Request, ErrorResponse> {
    let given = |name: &str| {
        params
            .get(name)
            .cloned()
            .ok_or_else(|| reject(StatusCode::BAD_REQUEST, &format!("{name} is required")))
    };
    let at = || {
        given("at")?
            .parse()
            .map_err(|_| reject(StatusCode::BAD_REQUEST, "at is a number"))
    };
    let shelf = replica::shelf(&given("shelf")?)
        .ok_or_else(|| reject(StatusCode::NOT_FOUND, "no such shelf"))?;
    let from = params.get("from").cloned();

    let action = match path {
        "replica" => Action::Manifest,
        "replica_read" => Action::Read(given("key")?),
        "replica_write" => Action::Write(given("key")?, from),
        "replica_save" => Action::Save(given("key")?, given("base")?, from),
        "replica_bury" => Action::Bury(given("key")?, given("id")?, at()?),
        "replica_mourn" => Action::Mourn(given("id")?, at()?),
        _ => return Err(reject(StatusCode::NOT_FOUND, "no such path")),
    };

    Ok(Request { shelf, action })
}

impl Host {
    pub(crate) async fn notes<S>(
        &self,
        request: Request,
        caller: Caller,
        ws: &mut WebSocketStream<S>,
    ) -> anyhow::Result<String>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        if !self.privileged(caller) {
            return Ok(DENIED.to_owned());
        }
        if let Caller::Peer(peer) = caller {
            lock(&AWAY).remove(&peer);
            lock(&HEARD).insert(peer, Instant::now());
        }
        let root = (request.shelf.root)(&self.dir);
        let reaps = request.shelf.name == CHANNELS.name && request.action.buries();
        let sent = if request.action.sends() {
            loop {
                match ws.next().await {
                    Some(Ok(Message::Text(text))) => break Some(text.to_string()),
                    Some(Ok(_)) => {}
                    Some(Err(error)) => return Err(error.into()),
                    None => anyhow::bail!("the device left before sending the item"),
                }
            }
        } else {
            None
        };

        let answer = tokio::task::spawn_blocking(move || {
            answer(
                request.shelf,
                &root,
                request.action,
                sent.unwrap_or_default(),
            )
        })
        .await?;
        if reaps {
            self.reap_channels();
        }

        Ok(answer.unwrap_or_else(|error| format!("{FAILED}{error:#}")))
    }

    pub(crate) fn replicate(self: &Arc<Self>) {
        let host = self.clone();
        tokio::spawn(async move {
            let mut settled = Settled::new();
            host.reap_channels();
            loop {
                for shelf in SHELVES {
                    host.level(shelf, &mut settled).await;
                }
                let _ = tokio::time::timeout(EVERY, WAKE.notified()).await;
            }
        });
    }

    async fn level(&self, shelf: &'static Shelf, settled: &mut Settled) {
        let root = (shelf.root)(&self.dir);
        if !root.exists() {
            return;
        }
        if let Err(error) = (shelf.prepare)(&root) {
            log::warn!("cannot prepare {}: {error:#}", shelf.name);
            return;
        }

        let peers = {
            let roster = lock(&self.roster);
            let mut peers = roster.others();
            peers.retain(|peer| roster.trusted(peer.id));

            peers
        };
        if peers.is_empty() {
            return;
        }

        let mine = print(&shelf.manifest(&root));
        let rests = |peer: EndpointId| {
            pushes(peer)
                && settled
                    .get(&(shelf.name, peer))
                    .is_some_and(|slot| slot.rests(mine))
        };
        let mut asks: FuturesUnordered<_> = peers
            .into_iter()
            .filter(|peer| !away(peer.id) && !rests(peer.id))
            .map(|peer| async move {
                let theirs = tokio::time::timeout(ASK_LIMIT, peer.manifest(shelf)).await;

                (peer, theirs)
            })
            .collect();

        while let Some((peer, theirs)) = asks.next().await {
            let theirs = match theirs {
                Ok(Ok(theirs)) => theirs,
                Ok(Err(error)) => {
                    log::debug!("cannot ask {} for {}: {error:#}", peer.name, shelf.name);
                    missed(peer.id);
                    continue;
                }
                Err(_) => {
                    missed(peer.id);
                    continue;
                }
            };
            lock(&AWAY).remove(&peer.id);

            let mine = shelf.manifest(&root);
            let slot = (shelf.name, peer.id);
            let pair = (print(&mine), print(&theirs));
            if let Some(known) = settled
                .get_mut(&slot)
                .filter(|known| known.pair == pair && known.quiet())
            {
                known.confirmed = Some(Instant::now());
                continue;
            }

            settled.remove(&slot);
            let work = shelf.settle(&root, &peer, &mine, &theirs);
            match tokio::time::timeout(SYNC_LIMIT, work).await {
                Ok(Ok(synced)) => {
                    if synced.changed == 0 {
                        let again = (synced.refused > 0).then(|| Instant::now() + RETRY);
                        let confirmed = None;
                        settled.insert(
                            slot,
                            Slot {
                                pair,
                                again,
                                confirmed,
                            },
                        );
                    } else if shelf.name == CHANNELS.name {
                        self.reap_channels();
                    }
                }
                Ok(Err(error)) => {
                    log::debug!("cannot sync {} with {}: {error:#}", shelf.name, peer.name);
                }
                Err(_) => log::warn!("{} did not sync {} in time", peer.name, shelf.name),
            }
        }
    }
}

pub(crate) fn wake() {
    WAKE.notify_one();
}

fn away(peer: EndpointId) -> bool {
    lock(&AWAY)
        .get(&peer)
        .is_some_and(|(_, until)| Instant::now() < *until)
}

// a device that asks here can also send its changes here, so it needs no question every 5 s
fn pushes(peer: EndpointId) -> bool {
    lock(&HEARD)
        .get(&peer)
        .is_some_and(|at| at.elapsed() < 2 * REST)
}

fn missed(peer: EndpointId) {
    let mut away = lock(&AWAY);
    let (misses, until) = away.entry(peer).or_insert((0, Instant::now()));
    *misses = (*misses + 1).min(MISSES);
    *until = Instant::now() + EVERY * (1 << *misses);
}

fn print(manifest: &Manifest) -> u64 {
    let mut hasher = DefaultHasher::new();
    manifest.hash(&mut hasher);

    hasher.finish()
}

fn answer(shelf: &Shelf, root: &Path, action: Action, sent: String) -> anyhow::Result<String> {
    Ok(match action {
        Action::Manifest => serde_json::to_string(&shelf.manifest(root))?,
        Action::Read(key) => shelf.read(root, &key)?,
        Action::Write(key, from) => shelf.write(root, &key, &sent, from.as_deref())?,
        Action::Save(key, base, from) => {
            replica::answer_saved(&shelf.save(root, &key, &sent, &base, from.as_deref())?)
        }
        Action::Bury(key, id, at) => {
            shelf.bury(root, &key, &id, at)?;
            "ok".to_owned()
        }
        Action::Mourn(id, at) => {
            replica::mourn(root, &id, at)?;
            "ok".to_owned()
        }
    })
}
