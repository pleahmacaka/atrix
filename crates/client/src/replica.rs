use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};

use crate::{FAILED, Remote, post, soon};

pub const TRASH: &str = ".trash";

pub const HISTORY: &str = ".history";

const GONE: &str = ".gone.json";

const POLICY: &str = ".policy.json";

const CONFLICT: &str = "conflict\n";

const REACH: Duration = Duration::from_secs(4);

type Stamp = (u64, Option<SystemTime>);

type Remembered = HashMap<PathBuf, (Stamp, Option<Entry>)>;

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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Manifest {
    pub items: Vec<Entry>,
    pub gone: BTreeMap<String, i64>,
    #[serde(default)]
    pub remote: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub key: String,
    pub hash: String,
    pub id: String,
    pub updated: i64,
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
    fn remembered(&self, root: &Path, key: String) -> Option<Entry> {
        let path = root.join(&key);
        let meta = std::fs::metadata(&path).ok()?;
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

    fn walk(&self, dir: &Path, prefix: &str, keys: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };

        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let key = format!("{prefix}{name}");
            if entry.path().is_dir() {
                self.walk(&entry.path(), &format!("{key}/"), keys);
            } else if name.ends_with(self.suffix) {
                keys.push(key);
            }
        }
    }

    fn keys(&self, root: &Path) -> Vec<String> {
        let mut keys = Vec::new();
        self.walk(root, "", &mut keys);

        keys
    }

    #[must_use]
    pub fn manifest(&self, root: &Path) -> Manifest {
        let items = self
            .keys(root)
            .into_iter()
            .filter_map(|key| self.remembered(root, key))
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
        let mut kept = false;

        if let Ok(old) = std::fs::read_to_string(root.join(key)) {
            if !same(&old) {
                target = self.free(root, key);
            } else if old == text {
                return Ok(target);
            } else {
                keep(root, &id, &old, self.suffix)?;
                kept = true;
            }
        }
        if let Some(from) = from.filter(|from| *from != target)
            && let Ok(old) = std::fs::read_to_string(root.join(from))
            && same(&old)
        {
            if !kept {
                keep(root, &id, &old, self.suffix)?;
            }
            atomic(&root.join(&target), text).context("cannot save the item")?;
            std::fs::remove_file(root.join(from)).context("cannot move the item")?;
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
            Some((known, updated)) if known == id && updated <= at => self.trash(root, key, at),
            _ => Ok(()),
        }
    }

    pub fn evict(&self, root: &Path, folder: &str) -> anyhow::Result<()> {
        let nested = format!("{folder}/");
        for key in self.keys(root) {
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
        let here = |key: &str| !mine.remote.iter().any(|folder| folder == top(key));
        let there = |key: &str| !theirs.remote.iter().any(|folder| folder == top(key));
        let mut changed = 0;

        for (id, at) in &theirs.gone {
            if mine.gone.get(id) < Some(at) {
                mourn(root, id, *at)?;
            }
        }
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
                self.trash(root, &entry.key, at)?;
                changed += 1;
            }
        }
        for entry in theirs.items.iter().filter(|entry| there(&entry.key)) {
            if let Some(at) = dead(entry) {
                remote.bury(self, &entry.key, &entry.id, at).await?;
            }
        }

        let live = |items: &[Entry], id: &str| {
            items
                .iter()
                .find(|entry| entry.id == id && dead(entry).is_none())
                .cloned()
        };
        let mut ids: Vec<(bool, String)> = (mine.items.iter().chain(&theirs.items))
            .filter(|entry| dead(entry).is_none())
            .map(|entry| (top(&entry.key) != crate::vaults::META, entry.id.clone()))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut seen = BTreeSet::new();
        ids.retain(|(_, id)| seen.insert(id.clone()));

        for (_, id) in ids {
            match (live(&mine.items, &id), live(&theirs.items, &id)) {
                (Some(near), Some(far)) if near.hash == far.hash => {}
                (Some(near), Some(far))
                    if (far.updated, &far.hash) > (near.updated, &near.hash) =>
                {
                    if here(&far.key) {
                        let text = remote.fetch(self, &far.key).await?;
                        self.write(root, &far.key, &text, Some(&near.key))?;
                    } else {
                        std::fs::remove_file(root.join(&near.key))?;
                    }
                    changed += 1;
                }
                (Some(near), Some(far)) => {
                    if there(&near.key) {
                        let text = self.read(root, &near.key)?;
                        if let Err(error) = remote.put(self, &near.key, &text, Some(&far.key)).await
                        {
                            log::debug!("cannot send {}: {error:#}", near.key);
                        }
                    }
                }
                (None, Some(far))
                    if here(&far.key)
                        && there(&far.key)
                        && (self.guard)(root, &far.key).is_ok() =>
                {
                    let text = remote.fetch(self, &far.key).await?;
                    self.write(root, &far.key, &text, None)?;
                    changed += 1;
                }
                (Some(near), None) if there(&near.key) => {
                    let text = self.read(root, &near.key)?;
                    if let Err(error) = remote.put(self, &near.key, &text, None).await {
                        log::debug!("cannot send {}: {error:#}", near.key);
                    }
                }
                _ => {}
            }
        }

        Ok(changed)
    }

    pub async fn holder(&self, peers: &[Remote], folder: &str) -> Option<(Remote, Manifest)> {
        let asks = peers.iter().map(|peer| async move {
            let started = Instant::now();
            let manifest = tokio::time::timeout(REACH, peer.manifest(self))
                .await
                .ok()?
                .ok()?;
            let holds = !manifest.remote.iter().any(|known| known == folder);

            holds.then(|| (started.elapsed(), peer.clone(), manifest))
        });
        let mut found: Vec<_> = futures_util::future::join_all(asks)
            .await
            .into_iter()
            .flatten()
            .collect();
        found.sort_by_key(|(took, _, _)| *took);

        found
            .into_iter()
            .next()
            .map(|(_, peer, manifest)| (peer, manifest))
    }

    pub async fn pull(
        &self,
        holder: &Remote,
        manifest: &Manifest,
        folder: &str,
        known: &BTreeMap<String, String>,
    ) -> anyhow::Result<Vec<(String, String)>> {
        let mut found = Vec::new();
        for entry in (manifest.items.iter()).filter(|entry| top(&entry.key) == folder) {
            let text = match known
                .get(&entry.key)
                .filter(|text| hash(text) == entry.hash)
            {
                Some(text) => text.clone(),
                None => holder.fetch(self, &entry.key).await?,
            };
            found.push((entry.key.clone(), text));
        }

        Ok(found)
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

        for name in names {
            let Some((holder, manifest)) = self.holder(peers, &name).await else {
                lent.holders.insert(name, None);
                continue;
            };
            match self.pull(&holder, &manifest, &name, known).await {
                Ok(found) => {
                    lent.texts.extend(found);
                    lent.holders.insert(name, Some(holder));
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

    async fn manifest(&self, shelf: &Shelf) -> anyhow::Result<Manifest> {
        let answer = self.poll("replica", &[("shelf", shelf.name)]).await?;

        Ok(serde_json::from_str(self.answered(&answer)?)?)
    }

    async fn fetch(&self, shelf: &Shelf, key: &str) -> anyhow::Result<String> {
        let answer = self
            .poll("replica_read", &[("shelf", shelf.name), ("key", key)])
            .await?;

        Ok(self.answered(&answer)?.to_owned())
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
    while dir.pop() && dir.starts_with(root) && dir != root {
        if std::fs::remove_dir(&dir).is_err() {
            break;
        }
    }
}
