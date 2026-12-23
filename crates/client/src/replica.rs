use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::Metadata;
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, bail};
use futures_util::future::ready;
use futures_util::{StreamExt, TryStreamExt, stream};
use serde::{Deserialize, Serialize};

use crate::{FAILED, Remote, post, soon};

pub const TRASH: &str = ".trash";

pub const HISTORY: &str = ".history";

const GONE: &str = ".gone.json";

const POLICY: &str = ".policy.json";

const CONFLICT: &str = "conflict\n";

const REACH: Duration = Duration::from_secs(4);

const FETCHES: usize = 8;

const JUNK: [&str; 3] = [".DS_Store", "Thumbs.db", "desktop.ini"];

type Stamp = (u64, Option<SystemTime>);

type Remembered = HashMap<PathBuf, (Stamp, Option<Entry>)>;

static MOURNING: Mutex<()> = Mutex::new(());

static ENTRIES: LazyLock<Mutex<Remembered>> = LazyLock::new(Mutex::default);

pub struct Shelf {
    pub name: &'static str,
    pub root: fn(&Path) -> PathBuf,
    pub suffix: &'static str,
    pub identity: fn(&str) -> Option<(String, i64)>,
    pub guard: fn(&Path, &str) -> anyhow::Result<()>,
    pub prepare: fn(&Path) -> anyhow::Result<()>,
}

pub const NOTES: Shelf = Shelf {
    name: "kg",
    root: notes_root,
    suffix: ".md",
    identity: frontmatter,
    guard: crate::vaults::guard,
    prepare: crate::vaults::migrate,
};

#[derive(Default)]
pub struct Lent {
    pub holders: BTreeMap<String, Option<Remote>>,
    pub texts: BTreeMap<String, String>,
}

pub const SHELVES: &[&Shelf] = &[&NOTES, &crate::bot::CHANNELS];

#[must_use]
pub fn shelf(name: &str) -> Option<&'static Shelf> {
    SHELVES.iter().copied().find(|shelf| shelf.name == name)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Manifest {
    pub items: Vec<Entry>,
    pub gone: BTreeMap<String, i64>,
    #[serde(default)]
    pub remote: Vec<String>,
}

impl Manifest {
    fn holds(&self, folder: &str) -> bool {
        !self.remote.iter().any(|known| known == folder)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Entry {
    pub key: String,
    pub hash: String,
    pub id: String,
    pub updated: i64,
}

pub struct Synced {
    pub changed: usize,
    pub refused: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saved {
    Done(String),
    Conflict(String),
}

#[must_use]
pub fn top(key: &str) -> &str {
    key.split_once('/').map_or("", |(top, _)| top)
}

#[must_use]
pub fn remote_folders(root: &Path) -> Vec<String> {
    let stored: Vec<String> = std::fs::read_to_string(root.join(POLICY))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    if stored.is_empty() {
        return stored;
    }
    let vaults = crate::vaults::list(root);

    stored
        .into_iter()
        .map(|entry| {
            (vaults.iter())
                .find(|vault| vault.id == entry)
                .map_or(entry, |vault| vault.name.clone())
        })
        .collect()
}

pub fn set_remote_folders(root: &Path, folders: &[String]) -> anyhow::Result<()> {
    std::fs::create_dir_all(root)?;
    let vaults = crate::vaults::list(root);
    let kept: Vec<String> = folders
        .iter()
        .filter(|folder| folder.as_str() != crate::vaults::META)
        .map(|folder| {
            (vaults.iter())
                .find(|vault| &vault.name == folder)
                .map_or_else(|| folder.clone(), |vault| vault.id.clone())
        })
        .collect();

    atomic(&root.join(POLICY), &serde_json::to_string_pretty(&kept)?)
}

impl Shelf {
    fn remembered(&self, root: &Path, key: String, meta: &Metadata) -> Option<Entry> {
        let path = root.join(&key);
        let stamp = (meta.len(), meta.modified().ok());
        let known = ENTRIES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&path)
            .filter(|(seen, _)| *seen == stamp)
            .map(|(_, entry)| entry.clone());
        if let Some(entry) = known {
            return entry;
        }

        let text = std::fs::read_to_string(&path).ok()?;
        let entry = self.entry(key, &text);
        ENTRIES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(path, (stamp, entry.clone()));

        entry
    }

    fn entry(&self, key: String, text: &str) -> Option<Entry> {
        let (id, updated) = (self.identity)(text)?;

        Some(Entry {
            hash: hash(text),
            key,
            id,
            updated,
        })
    }

    #[must_use]
    pub fn safe(&self, key: &str) -> bool {
        let normal = Path::new(key).components().all(|part| match part {
            Component::Normal(part) => !part.to_string_lossy().starts_with('.'),
            _ => false,
        });

        normal && key.ends_with(self.suffix) && !key.contains(['\\', ':'])
    }

    fn walk(&self, dir: &Path, prefix: &str, found: &mut Vec<(String, Metadata)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };

        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let meta = match entry.metadata() {
                Ok(meta) if meta.is_symlink() => std::fs::metadata(entry.path()),
                meta => meta,
            };
            let Ok(meta) = meta else {
                continue;
            };
            let key = format!("{prefix}{name}");
            if meta.is_dir() {
                self.walk(&entry.path(), &format!("{key}/"), found);
            } else if name.ends_with(self.suffix) {
                found.push((key, meta));
            }
        }
    }

    fn files(&self, root: &Path) -> Vec<(String, Metadata)> {
        let mut found = Vec::new();
        self.walk(root, "", &mut found);

        found
    }

    #[must_use]
    pub fn manifest(&self, root: &Path) -> Manifest {
        let items = self
            .files(root)
            .into_iter()
            .filter_map(|(key, meta)| self.remembered(root, key, &meta))
            .collect();

        Manifest {
            items,
            gone: gone(root),
            remote: remote_folders(root),
        }
    }

    fn held(root: &Path, key: &str) -> bool {
        !remote_folders(root).iter().any(|folder| folder == top(key))
    }

    pub fn read(&self, root: &Path, key: &str) -> anyhow::Result<String> {
        if !self.safe(key) {
            bail!("The path {key} leaves the synced folder.");
        }

        std::fs::read_to_string(root.join(key)).with_context(|| format!("cannot read {key}"))
    }

    fn free(&self, root: &Path, key: &str) -> String {
        let base = key.strip_suffix(self.suffix).unwrap_or(key);

        (2..)
            .map(|n| format!("{base} {n}{}", self.suffix))
            .find(|key| !root.join(key).exists())
            .unwrap_or_else(|| key.to_owned())
    }

    pub fn write(
        &self,
        root: &Path,
        key: &str,
        text: &str,
        from: Option<&str>,
    ) -> anyhow::Result<String> {
        if !self.safe(key) || from.is_some_and(|from| !self.safe(from)) {
            bail!("The path {key} leaves the synced folder.");
        }
        if !Self::held(root, key) {
            bail!("This device keeps {} on other devices.", top(key));
        }
        (self.guard)(root, key)?;
        let (id, _) = (self.identity)(text).context("The item has no id.")?;
        let same = |old: &str| (self.identity)(old).is_some_and(|(old, _)| old == id);
        let mut target = key.to_owned();
        let mut kept = None;

        if let Ok(old) = std::fs::read_to_string(root.join(key)) {
            if !same(&old) {
                target = self.free(root, key);
            } else if old == text {
                return Ok(target);
            } else {
                keep(root, &id, &old, self.suffix)?;
                kept = Some(old);
            }
        }
        if let Some(from) = from.filter(|from| *from != target)
            && let Ok(old) = std::fs::read_to_string(root.join(from))
            && same(&old)
        {
            if kept.as_deref() != Some(old.as_str()) {
                keep(root, &id, &old, self.suffix)?;
            }
            let path = root.join(&target);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).context("cannot move the item")?;
            }
            // on Windows and macOS both names can be one file, so never write first and delete after
            std::fs::rename(root.join(from), &path).context("cannot move the item")?;
            atomic(&path, text).context("cannot save the item")?;
            prune(root, from);

            return Ok(target);
        }

        atomic(&root.join(&target), text).context("cannot save the item")?;

        Ok(target)
    }

    pub fn save(
        &self,
        root: &Path,
        key: &str,
        text: &str,
        base: &str,
        from: Option<&str>,
    ) -> anyhow::Result<Saved> {
        let at = from.unwrap_or(key);
        if let Ok(current) = std::fs::read_to_string(root.join(at))
            && hash(&current) != base
        {
            return Ok(Saved::Conflict(current));
        }

        self.write(root, key, text, from).map(Saved::Done)
    }

    pub fn trash(&self, root: &Path, key: &str, at: i64) -> anyhow::Result<()> {
        let text = self.read(root, key)?;
        let target = root
            .join(TRASH)
            .join(ulid::Ulid::generate().to_string())
            .join(key);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).context("cannot move the item to the trash")?;
        }
        std::fs::rename(root.join(key), target).context("cannot move the item to the trash")?;
        if let Some((id, _)) = (self.identity)(&text) {
            mourn(root, &id, at)?;
        }

        Ok(())
    }

    pub fn bury(&self, root: &Path, key: &str, id: &str, at: i64) -> anyhow::Result<()> {
        mourn(root, id, at)?;
        let Ok(text) = self.read(root, key) else {
            return Ok(());
        };

        match (self.identity)(&text) {
            Some((known, updated)) if known == id && updated <= at => {
                self.trash(root, key, at)?;
                prune(root, key);

                Ok(())
            }
            _ => Ok(()),
        }
    }

    #[must_use]
    pub(crate) fn alive(&self, root: &Path, folder: &str) -> bool {
        let manifest = self.manifest(root);

        (manifest.items.iter())
            .filter(|entry| top(&entry.key) == folder)
            .any(|entry| (manifest.gone.get(&entry.id)).is_none_or(|at| entry.updated > *at))
    }

    fn stray(&self, dir: &Path) -> Option<PathBuf> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Some(dir.to_owned());
        };

        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if JUNK.contains(&name.as_str()) {
                continue;
            }
            if name.starts_with('.') {
                return Some(path);
            }
            if path.is_dir() {
                if let Some(found) = self.stray(&path) {
                    return Some(found);
                }
                continue;
            }
            let syncs = name.ends_with(self.suffix)
                && std::fs::read_to_string(&path)
                    .is_ok_and(|text| (self.identity)(&text).is_some());
            if !syncs {
                return Some(path);
            }
        }

        None
    }

    pub async fn release(&self, root: &Path, remote: &Remote, folder: &str) -> anyhow::Result<()> {
        self.sync(root, remote).await?;
        let theirs = remote.manifest(self).await?;

        let dir = root.join(folder);
        if dir.exists()
            && let Some(stray) = self.stray(&dir)
        {
            let stray = stray.strip_prefix(root).unwrap_or(&stray).display();
            bail!("{stray} does not sync to other devices. Move it out of {folder} and try again.");
        }
        let unsent = (self.manifest(root).items.into_iter())
            .filter(|entry| top(&entry.key) == folder)
            .find(|entry| {
                !(theirs.items.iter()).any(|far| far.id == entry.id && far.hash == entry.hash)
            });
        if let Some(entry) = unsent {
            bail!(
                "{} did not reach {}. Unarchive {folder} if it is archived, then try again.",
                entry.key,
                remote.name
            );
        }

        self.evict(root, folder)
    }

    fn evict(&self, root: &Path, folder: &str) -> anyhow::Result<()> {
        let nested = format!("{folder}/");
        for (key, _) in self.files(root) {
            if !key.starts_with(&nested) {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(root.join(&key))
                && let Some((id, _)) = (self.identity)(&text)
                && let Some(dir) = history(root, &id)
            {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        if let Ok(slots) = std::fs::read_dir(root.join(TRASH)) {
            for slot in slots.flatten() {
                if slot.path().join(folder).exists() {
                    std::fs::remove_dir_all(slot.path()).context("cannot clear the trash")?;
                }
            }
        }
        let dir = root.join(folder);
        if dir.exists() {
            std::fs::remove_dir_all(dir).context("cannot remove the folder")?;
        }

        Ok(())
    }

    pub async fn sync(&self, root: &Path, remote: &Remote) -> anyhow::Result<usize> {
        let theirs = remote.manifest(self).await?;
        let mine = self.manifest(root);

        Ok(self.settle(root, remote, &mine, &theirs).await?.changed)
    }

    pub async fn settle(
        &self,
        root: &Path,
        remote: &Remote,
        mine: &Manifest,
        theirs: &Manifest,
    ) -> anyhow::Result<Synced> {
        let here = |key: &str| mine.holds(top(key));
        let there = |key: &str| theirs.holds(top(key));
        let mut changed = 0;
        let mut refused = 0;

        for (id, at) in &theirs.gone {
            if mine.gone.get(id) < Some(at) {
                mourn(root, id, *at)?;
            }
        }
        // 0.4.10 rewrites its deletion record without a lock, so deletions go one at a time
        for (id, at) in &mine.gone {
            if theirs.gone.get(id) < Some(at) {
                remote.mourn(self, id, *at).await?;
            }
        }
        let mut buried = mine.gone.clone();
        for (id, at) in &theirs.gone {
            let known = buried.entry(id.clone()).or_insert(*at);
            *known = (*known).max(*at);
        }
        let dead = |entry: &Entry| {
            buried
                .get(&entry.id)
                .filter(|at| entry.updated <= **at)
                .copied()
        };

        for entry in &mine.items {
            if let Some(at) = dead(entry) {
                self.bury(root, &entry.key, &entry.id, at)?;
                changed += 1;
            }
        }
        for entry in theirs.items.iter().filter(|entry| there(&entry.key)) {
            if let Some(at) = dead(entry) {
                remote.bury(self, &entry.key, &entry.id, at).await?;
            }
        }

        let live = |items: &[Entry]| {
            let mut live: HashMap<String, Entry> = HashMap::new();
            for entry in items.iter().filter(|entry| dead(entry).is_none()) {
                live.entry(entry.id.clone())
                    .or_insert_with(|| entry.clone());
            }

            live
        };
        let (near, far) = (live(&mine.items), live(&theirs.items));
        let mut ids: Vec<(bool, String)> = (mine.items.iter().chain(&theirs.items))
            .filter(|entry| dead(entry).is_none())
            .map(|entry| (top(&entry.key) != crate::vaults::META, entry.id.clone()))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut seen = BTreeSet::new();
        ids.retain(|(_, id)| seen.insert(id.clone()));
        // the vault descriptions decide which of the other items this device takes
        let (vaults, items): (Vec<_>, Vec<_>) = ids.into_iter().partition(|(item, _)| !item);

        for group in [vaults, items] {
            let wanted = group.iter().filter_map(|(_, id)| {
                let theirs = far.get(id).filter(|theirs| here(&theirs.key))?;
                let takes = match near.get(id) {
                    Some(ours) if ours.hash == theirs.hash => false,
                    Some(ours) => (theirs.updated, &theirs.hash) > (ours.updated, &ours.hash),
                    None => there(&theirs.key) && (self.guard)(root, &theirs.key).is_ok(),
                };

                takes.then(|| theirs.key.clone())
            });
            let mut texts = remote.fetch_all(self, wanted.collect()).await?;
            let mut taken = |key: &str| {
                texts
                    .remove(key)
                    .with_context(|| format!("{key} was not fetched"))
            };

            let pushes = group.iter().filter_map(|(_, id)| {
                let ours = near.get(id).filter(|ours| there(&ours.key))?;
                let theirs = far.get(id);
                let kept = theirs.is_some_and(|theirs| {
                    theirs.hash == ours.hash
                        || (theirs.updated, &theirs.hash) > (ours.updated, &ours.hash)
                });

                (!kept).then(|| (ours.clone(), theirs.cloned()))
            });
            let pushes: Vec<_> = pushes.collect();
            refused += stream::iter(pushes)
                .map(|(ours, theirs)| async move {
                    let sent = self.push(root, remote, &ours, theirs.as_ref()).await;

                    usize::from(!sent)
                })
                .buffer_unordered(FETCHES)
                .fold(0, |sum, failed| ready(sum + failed))
                .await;

            for (_, id) in &group {
                match (near.get(id), far.get(id)) {
                    (Some(near), Some(far)) if near.hash == far.hash => {}
                    (Some(near), Some(far))
                        if (far.updated, &far.hash) > (near.updated, &near.hash) =>
                    {
                        if here(&far.key) {
                            let text = taken(&far.key)?;
                            let saved =
                                self.save(root, &far.key, &text, &near.hash, Some(&near.key))?;
                            if matches!(saved, Saved::Conflict(_)) {
                                log::debug!("{} changed during the sync", near.key);
                                continue;
                            }
                        } else if (self.read(root, &near.key))
                            .is_ok_and(|text| hash(&text) == near.hash)
                        {
                            std::fs::remove_file(root.join(&near.key))?;
                        }
                        changed += 1;
                    }
                    (None, Some(far))
                        if here(&far.key)
                            && there(&far.key)
                            && (self.guard)(root, &far.key).is_ok() =>
                    {
                        let text = taken(&far.key)?;
                        self.write(root, &far.key, &text, None)?;
                        changed += 1;
                    }
                    _ => {}
                }
            }
        }

        Ok(Synced { changed, refused })
    }

    async fn push(
        &self,
        root: &Path,
        remote: &Remote,
        ours: &Entry,
        theirs: Option<&Entry>,
    ) -> bool {
        let sent = async {
            let text = self.read(root, &ours.key)?;
            let Some(theirs) = theirs else {
                return remote.put(self, &ours.key, &text, None).await.map(drop);
            };
            let from = Some(theirs.key.as_str());
            let saved = remote
                .save(self, &ours.key, &text, &theirs.hash, from)
                .await?;
            if matches!(saved, Saved::Conflict(_)) {
                log::debug!("{} changed on {}", theirs.key, remote.name);
            }

            anyhow::Ok(())
        };

        sent.await
            .inspect_err(|error| log::debug!("cannot send {}: {error:#}", ours.key))
            .is_ok()
    }

    async fn survey(&self, peers: &[Remote]) -> Vec<(Remote, Manifest)> {
        let asks = peers.iter().map(|peer| async move {
            let started = Instant::now();
            let manifest = tokio::time::timeout(REACH, peer.manifest(self))
                .await
                .ok()?
                .ok()?;

            Some((started.elapsed(), peer.clone(), manifest))
        });
        let mut found: Vec<_> = futures_util::future::join_all(asks)
            .await
            .into_iter()
            .flatten()
            .collect();
        found.sort_by_key(|(took, _, _)| *took);

        found
            .into_iter()
            .map(|(_, peer, manifest)| (peer, manifest))
            .collect()
    }

    pub async fn holder(&self, peers: &[Remote], folder: &str) -> Option<Remote> {
        (self.survey(peers).await.into_iter())
            .find(|(_, manifest)| manifest.holds(folder))
            .map(|(peer, _)| peer)
    }

    pub async fn pull(
        &self,
        holder: &Remote,
        manifest: &Manifest,
        folder: &str,
        known: &BTreeMap<String, String>,
    ) -> anyhow::Result<Vec<(String, String)>> {
        let entries: Vec<&Entry> = (manifest.items.iter())
            .filter(|entry| top(&entry.key) == folder)
            .collect();
        let kept = |entry: &Entry| {
            known
                .get(&entry.key)
                .filter(|text| hash(text) == entry.hash)
        };
        let missing = (entries.iter())
            .filter(|entry| kept(entry).is_none())
            .map(|entry| entry.key.clone())
            .collect();
        let mut texts = holder.fetch_all(self, missing).await?;

        Ok(entries
            .into_iter()
            .filter_map(|entry| {
                let text = kept(entry).cloned().or_else(|| texts.remove(&entry.key))?;

                Some((entry.key.clone(), text))
            })
            .collect())
    }

    pub async fn send(
        &self,
        holder: &Remote,
        key: &str,
        text: &str,
        base: &str,
        from: Option<&str>,
    ) -> anyhow::Result<Saved> {
        holder.save(self, key, text, base, from).await
    }

    pub async fn place(&self, holder: &Remote, key: &str, text: &str) -> anyhow::Result<String> {
        holder.put(self, key, text, None).await
    }

    pub async fn borrow(
        &self,
        peers: &[Remote],
        names: Vec<String>,
        known: &BTreeMap<String, String>,
    ) -> Lent {
        let mut lent = Lent::default();
        let answers = self.survey(peers).await;

        for name in names {
            let Some((holder, manifest)) =
                (answers.iter()).find(|(_, manifest)| manifest.holds(&name))
            else {
                lent.holders.insert(name, None);
                continue;
            };
            match self.pull(holder, manifest, &name, known).await {
                Ok(found) => {
                    lent.texts.extend(found);
                    lent.holders.insert(name, Some(holder.clone()));
                }
                Err(error) => {
                    log::debug!("cannot borrow {name}: {error:#}");
                    lent.holders.insert(name, None);
                }
            }
        }

        lent
    }

    pub async fn discard(&self, holder: &Remote, key: &str, id: &str) -> anyhow::Result<()> {
        holder.bury(self, key, id, now()).await
    }
}

fn notes_root(dir: &Path) -> PathBuf {
    dir.join("kg").join("data").join("atrix-kg")
}

#[must_use]
pub fn hash(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }

    format!("{hash:016x}")
}

#[must_use]
pub fn field(text: &str, name: &str) -> Option<String> {
    let mut lines = text.lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }

    lines
        .take_while(|line| line.trim_end() != "---")
        .find_map(|line| {
            let value = line.strip_prefix(name)?.strip_prefix(':')?;
            Some(value.trim().trim_matches(['"', '\'']).to_owned())
        })
}

#[must_use]
pub fn frontmatter(text: &str) -> Option<(String, i64)> {
    let id = field(text, "id").filter(|id| !id.is_empty())?;
    let updated = field(text, "updated_at")
        .and_then(|at| at.parse::<jiff::Timestamp>().ok())
        .map_or(0, |at| at.as_millisecond());

    Some((id, updated))
}

#[must_use]
pub fn now() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

#[must_use]
pub fn gone(root: &Path) -> BTreeMap<String, i64> {
    std::fs::read_to_string(root.join(GONE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub(crate) fn atomic(path: &Path, text: &str) -> anyhow::Result<()> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    let temp = path.with_file_name(format!(".{}.tmp", name.unwrap_or_default()));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path)?;

    Ok(())
}

pub fn mourn(root: &Path, id: &str, at: i64) -> anyhow::Result<()> {
    let _alone = MOURNING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut known = gone(root);
    if known.get(id).is_some_and(|known| *known >= at) {
        return Ok(());
    }
    known.insert(id.to_owned(), at);

    atomic(&root.join(GONE), &serde_json::to_string_pretty(&known)?)
        .context("cannot record the deleted item")
}

#[must_use]
pub fn history(root: &Path, id: &str) -> Option<PathBuf> {
    let safe: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .collect();

    (!safe.is_empty()).then(|| root.join(HISTORY).join(safe))
}

pub fn keep(root: &Path, id: &str, text: &str, suffix: &str) -> anyhow::Result<()> {
    let Some(dir) = history(root, id) else {
        return Ok(());
    };
    std::fs::create_dir_all(&dir).context("cannot keep the previous version")?;

    std::fs::write(
        dir.join(format!("{}{suffix}", ulid::Ulid::generate())),
        text,
    )
    .context("cannot keep the previous version")
}

#[must_use]
pub fn answer_saved(saved: &Saved) -> String {
    match saved {
        Saved::Done(key) => key.clone(),
        Saved::Conflict(text) => format!("{CONFLICT}{text}"),
    }
}

impl Remote {
    pub async fn peers(&self) -> Vec<Remote> {
        self.devices()
            .await
            .unwrap_or_default()
            .iter()
            .filter(|member| member.present())
            .filter_map(crate::Member::remote)
            .collect()
    }

    pub async fn manifest(&self, shelf: &Shelf) -> anyhow::Result<Manifest> {
        let answer = self.recall("replica", &[("shelf", shelf.name)]).await?;

        Ok(serde_json::from_str(self.answered(&answer)?)?)
    }

    async fn fetch(&self, shelf: &Shelf, key: &str) -> anyhow::Result<String> {
        let answer = self
            .poll("replica_read", &[("shelf", shelf.name), ("key", key)])
            .await?;

        Ok(self.answered(&answer)?.to_owned())
    }

    async fn fetch_all(
        &self,
        shelf: &Shelf,
        keys: Vec<String>,
    ) -> anyhow::Result<HashMap<String, String>> {
        stream::iter(keys)
            .map(|key| async move {
                let text = self.fetch(shelf, &key).await?;

                anyhow::Ok((key, text))
            })
            .buffer_unordered(FETCHES)
            .try_collect()
            .await
    }

    async fn put(
        &self,
        shelf: &Shelf,
        key: &str,
        text: &str,
        from: Option<&str>,
    ) -> anyhow::Result<String> {
        let mut params = vec![("shelf", shelf.name), ("key", key)];
        if let Some(from) = from {
            params.push(("from", from));
        }
        let url = self.url("replica_write", &params).await?;
        let answer = soon(post(url, Some(text.to_owned()))).await?;

        Ok(self.answered(&answer)?.to_owned())
    }

    async fn save(
        &self,
        shelf: &Shelf,
        key: &str,
        text: &str,
        base: &str,
        from: Option<&str>,
    ) -> anyhow::Result<Saved> {
        let mut params = vec![("shelf", shelf.name), ("key", key), ("base", base)];
        if let Some(from) = from {
            params.push(("from", from));
        }
        let url = self.url("replica_save", &params).await?;
        let answer = soon(post(url, Some(text.to_owned()))).await?;
        if let Some(error) = answer.strip_prefix(FAILED) {
            bail!("{error}");
        }

        Ok(match self.answered(&answer)?.strip_prefix(CONFLICT) {
            Some(theirs) => Saved::Conflict(theirs.to_owned()),
            None => Saved::Done(answer),
        })
    }

    async fn bury(&self, shelf: &Shelf, key: &str, id: &str, at: i64) -> anyhow::Result<()> {
        let at = at.to_string();
        let params = [("shelf", shelf.name), ("key", key), ("id", id), ("at", &at)];
        let answer = self.poll("replica_bury", &params).await?;
        self.answered(&answer)?;

        Ok(())
    }

    async fn mourn(&self, shelf: &Shelf, id: &str, at: i64) -> anyhow::Result<()> {
        let at = at.to_string();
        let params = [("shelf", shelf.name), ("id", id), ("at", &at)];
        let answer = self.poll("replica_mourn", &params).await?;
        self.answered(&answer)?;

        Ok(())
    }
}

fn prune(root: &Path, key: &str) {
    let mut dir = root.join(key);
    // a missing Vault folder makes the next migrate treat every vault as an old loose note
    let meta = root.join(crate::vaults::META);
    while dir.pop() && dir.starts_with(root) && dir != root && dir != meta {
        if std::fs::remove_dir(&dir).is_err() {
            break;
        }
    }
}
