mod relocate;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::Context as _;
use atrix_client::bot::{self, CHANNELS, Channel, DEFAULT_HARNESS, EVERYTHING};
use atrix_client::replica::{self, Shelf};
use atrix_client::{DENIED, FAILED, SessionEntry};
use serde::Deserialize;
use tokio_tungstenite::tungstenite::handshake::server::ErrorResponse;
use tokio_tungstenite::tungstenite::http::StatusCode;

use crate::{Caller, Host, lock, reject};

const LEGACY: &str = "channels.json";

const MIGRATED: &str = "channels.json.migrated";

static OPENING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) enum Request {
    List,
    Put(Fields),
    Drop(String),
    Open(String, bool),
}

#[derive(Default)]
pub(crate) struct Fields {
    id: Option<String>,
    name: Option<String>,
    harness: Option<String>,
    owner: Option<String>,
}

#[derive(Deserialize)]
struct Legacy {
    id: String,
    name: String,
    harness: String,
    #[serde(default)]
    session: Option<String>,
}

pub(crate) fn request(
    path: &str,
    params: &HashMap<String, String>,
) -> Result<Request, ErrorResponse> {
    let given = |name: &str| {
        params
            .get(name)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    let id = || {
        given("id")
            .filter(|id| bot::valid(id))
            .ok_or_else(|| reject(StatusCode::BAD_REQUEST, "a valid id is required"))
    };

    match path {
        "bot" => Ok(Request::List),
        "bot_put" => Ok(Request::Put(Fields {
            id: given("id"),
            name: given("name"),
            harness: given("harness"),
            owner: given("owner"),
        })),
        "bot_drop" => Ok(Request::Drop(id()?)),
        "bot_open" => Ok(Request::Open(id()?, given("fresh").as_deref() == Some("1"))),
        _ => Err(reject(StatusCode::NOT_FOUND, "no such path")),
    }
}

pub(crate) fn seed(dir: &Path, me: &str, name: &str) {
    if let Err(error) = migrate(dir, me, name) {
        log::warn!("cannot move the old channels: {error:#}");
    }

    let root = (CHANNELS.root)(dir);
    relocate::all(dir, me, &list(&root));
    let gone = replica::gone(&root).contains_key(EVERYTHING);
    if gone || find(&root, EVERYTHING).is_some() {
        return;
    }
    let everything = Channel {
        id: EVERYTHING.to_owned(),
        name: "Everything".to_owned(),
        harness: DEFAULT_HARNESS.to_owned(),
        owner: me.to_owned(),
        session: None,
        updated: 0,
    };
    if let Err(error) = store(&root, &everything) {
        log::warn!("cannot create the Everything channel: {error:#}");
    }
}

fn migrate(dir: &Path, me: &str, name: &str) -> anyhow::Result<()> {
    let Ok(text) = std::fs::read_to_string(dir.join(LEGACY)) else {
        return Ok(());
    };
    let root = (CHANNELS.root)(dir);
    let legacy: Vec<Legacy> = serde_json::from_str(&text)?;

    for old in legacy {
        let mut channel = Channel {
            id: old.id,
            name: old.name,
            harness: old.harness,
            owner: me.to_owned(),
            session: old.session,
            updated: replica::now(),
        };
        if channel.id == EVERYTHING {
            channel.updated = 1;
            let taken = find(&root, EVERYTHING).is_some_and(|known| known.owner != me);
            if taken && channel.session.is_some() {
                channel.id = format!("{EVERYTHING}-{}", me.get(..8).unwrap_or(me));
                channel.name = format!("Everything {name}");
                channel.updated = replica::now();
            } else if taken {
                continue;
            }
        }
        if !bot::valid(&channel.id) || find(&root, &channel.id).is_some() {
            continue;
        }
        store(&root, &channel)?;
    }

    std::fs::rename(dir.join(LEGACY), dir.join(MIGRATED))?;

    Ok(())
}

pub(crate) fn claim(dir: &Path, entry: &mut SessionEntry) -> bool {
    let owner = list(&(CHANNELS.root)(dir))
        .into_iter()
        .find(|channel| channel.session.as_deref() == Some(entry.id.as_str()));
    if let Some(channel) = &owner {
        entry.cwd = bot::folder(dir, &channel.id);
    }

    owner.is_some()
}

fn buried(root: &Path) -> Vec<Channel> {
    let slots = std::fs::read_dir(root.join(replica::TRASH))
        .into_iter()
        .flatten();

    slots
        .flatten()
        .filter_map(|slot| std::fs::read_dir(slot.path()).ok())
        .flatten()
        .flatten()
        .filter_map(|item| std::fs::read_to_string(item.path()).ok())
        .filter_map(|text| serde_json::from_str(&text).ok())
        .collect()
}

fn clear(dir: &Path, id: &str) {
    for folder in [bot::folders(dir), bot::legacy_folders(dir)].map(|root| root.join(id)) {
        if folder.is_dir()
            && let Err(error) = std::fs::remove_dir(&folder)
        {
            log::debug!("keeping {}: {error}", folder.display());
        }
    }
}

fn list(root: &Path) -> Vec<Channel> {
    let shelf: &Shelf = &CHANNELS;
    let mut channels: Vec<Channel> = shelf
        .manifest(root)
        .items
        .iter()
        .filter_map(|entry| shelf.read(root, &entry.key).ok())
        .filter_map(|text| serde_json::from_str(&text).ok())
        .collect();
    channels.sort_by(|a, b| {
        (a.id != EVERYTHING)
            .cmp(&(b.id != EVERYTHING))
            .then_with(|| a.id.cmp(&b.id))
    });

    channels
}

fn find(root: &Path, id: &str) -> Option<Channel> {
    let text = CHANNELS.read(root, &bot::key(id)).ok()?;

    serde_json::from_str(&text).ok()
}

fn store(root: &Path, channel: &Channel) -> anyhow::Result<()> {
    let text = serde_json::to_string_pretty(channel)?;
    CHANNELS.write(root, &channel.key(), &text, None)?;

    Ok(())
}

impl Host {
    pub(crate) async fn bot(self: &Arc<Self>, request: Request, caller: Caller) -> String {
        if !self.privileged(caller) {
            return DENIED.to_owned();
        }
        let answer = match request {
            Request::List => serde_json::to_string(&list(&self.bot_root())).map_err(Into::into),
            Request::Put(fields) => self.put_channel(fields),
            Request::Drop(id) => self.drop_channel(&id),
            Request::Open(id, fresh) => self.open_channel(&id, fresh).await,
        };

        answer.unwrap_or_else(|error| format!("{FAILED}{error:#}"))
    }

    fn bot_root(&self) -> std::path::PathBuf {
        (CHANNELS.root)(&self.dir)
    }

    fn put_channel(self: &Arc<Self>, fields: Fields) -> anyhow::Result<String> {
        let root = self.bot_root();
        let known = fields.id.as_deref().and_then(|id| find(&root, id));
        let mut channel = match (known, fields.id) {
            (Some(known), _) => known,
            (None, Some(_)) => {
                anyhow::bail!("This channel was deleted on another device. Pick another channel.")
            }
            (None, None) => Channel {
                id: uuid::Uuid::new_v4().simple().to_string(),
                name: String::new(),
                harness: DEFAULT_HARNESS.to_owned(),
                owner: self.me.id.to_string(),
                session: None,
                updated: 0,
            },
        };

        if let Some(name) = fields.name {
            channel.name = name;
        }
        anyhow::ensure!(!channel.name.is_empty(), "The channel needs a name.");
        let moved = fields.owner.is_some_and(|owner| {
            let moved = owner != channel.owner;
            channel.owner = owner;
            moved
        });
        let switched = fields.harness.is_some_and(|harness| {
            let switched = harness != channel.harness;
            channel.harness = harness;
            switched
        });
        if moved || switched {
            channel.session = None;
        }
        channel.updated = replica::now();

        store(&root, &channel)?;
        self.spread_channels();

        Ok(serde_json::to_string(&channel)?)
    }

    fn drop_channel(self: &Arc<Self>, id: &str) -> anyhow::Result<String> {
        anyhow::ensure!(
            id != EVERYTHING,
            "The Everything channel cannot be deleted."
        );
        let root = self.bot_root();
        if let Some(channel) = find(&root, id) {
            if channel.owner == self.me.id.to_string()
                && let Some(session) = channel.session.clone()
            {
                self.close(&(channel.harness.clone(), session));
            }
            CHANNELS.trash(&root, &channel.key(), replica::now())?;
            clear(&self.dir, id);
            self.spread_channels();
        }

        Ok("ok".to_owned())
    }

    pub(crate) fn reap_channels(&self) {
        let root = self.bot_root();
        let gone = replica::gone(&root);
        if gone.is_empty() {
            return;
        }
        let me = self.me.id.to_string();

        for channel in buried(&root) {
            if !gone.contains_key(&channel.id) || find(&root, &channel.id).is_some() {
                continue;
            }
            if channel.owner == me
                && let Some(session) = channel.session
            {
                self.close(&(channel.harness, session));
            }
            clear(&self.dir, &channel.id);
        }
    }

    async fn open_channel(self: &Arc<Self>, id: &str, fresh: bool) -> anyhow::Result<String> {
        let _opening = OPENING.lock().await;
        let root = self.bot_root();
        let mut channel = find(&root, id)
            .context("This channel was deleted on another device. Pick another channel.")?;
        anyhow::ensure!(
            channel.owner == self.me.id.to_string(),
            "This channel moved to another device. Open it again to reach that device."
        );
        let me = self.me.id.to_string();
        let busy = |session: &str| {
            let attached =
                lock(&self.attached).contains_key(&(channel.harness.clone(), session.to_owned()));

            attached || crate::live::live_sessions().contains(session)
        };
        if let Err(error) = relocate::one(&self.dir, &me, &channel, busy) {
            log::warn!("channel {id} keeps its old folder: {error:#}");
        }
        let cwd = bot::folder(&self.dir, &channel.id);

        if let Some(entry) = channel.entry(cwd.clone()).filter(|_| !fresh)
            && self
                .resumable(&(entry.harness.clone(), entry.id.clone()))
                .await
        {
            return Ok(serde_json::to_string(&entry)?);
        }

        let name = self.me().name;
        let harness = channel.harness.clone();
        std::fs::create_dir_all(&cwd)?;
        let created: SessionEntry = self
            .create(channel.harness.clone(), cwd, Vec::new(), true, None)
            .await
            .map_err(|error| {
                log::warn!("cannot start channel {id}: {error:#}");
                anyhow::anyhow!(
                    "Cannot start this channel on {name}. Make sure {harness} is installed there."
                )
            })?;
        channel.session = Some(created.id.clone());
        channel.updated = replica::now();
        store(&root, &channel)?;
        self.spread_channels();

        Ok(serde_json::to_string(&created)?)
    }

    async fn resumable(&self, key: &(String, String)) -> bool {
        if lock(&self.attached).contains_key(key) || lock(&self.catalog).contains_key(key) {
            return true;
        }
        self.refresh().await;

        lock(&self.catalog).contains_key(key)
    }

    fn spread_channels(self: &Arc<Self>) {
        let host = self.clone();
        tokio::spawn(async move {
            let root = host.bot_root();
            let peers = lock(&host.roster).others();
            for peer in peers {
                if !lock(&host.roster).trusted(peer.id) {
                    continue;
                }
                if let Err(error) = CHANNELS.sync(&root, &peer).await {
                    log::debug!("cannot share channels with {}: {error:#}", peer.name);
                }
            }
        });
    }
}
