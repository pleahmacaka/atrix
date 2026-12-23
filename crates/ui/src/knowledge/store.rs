use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context as _, anyhow, bail};
use atrix_client::replica::TRASH;
use serde_json::{Map, Value, json};

mod archive;

pub use archive::{Trashed, Version, history, purge, restore, trash, trashed};

const FENCE: &str = "---\n";

const FENCE_END: &str = "\n---\n";

const DOCUMENT: &str = ".md";

const MENTIONS: &str = "mentions";

const STAMP: &str = "%Y-%m-%dT%H:%M:%S%:z";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Link {
    pub to: String,
    pub rel: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Actor {
    Human {
        name: String,
        device: String,
    },
    Agent {
        harness: String,
        model: String,
        device: String,
    },
}

impl Actor {
    fn parse(value: &Value) -> Option<Self> {
        let field = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };

        match value.get("kind")?.as_str()? {
            "agent" => Some(Self::Agent {
                harness: field("harness"),
                model: field("model"),
                device: field("device"),
            }),
            _ => Some(Self::Human {
                name: field("name"),
                device: field("device"),
            }),
        }
    }

    pub fn to_value(&self) -> Value {
        match self {
            Self::Human { name, device } => {
                json!({ "kind": "human", "name": name, "device": device })
            }
            Self::Agent {
                harness,
                model,
                device,
            } => json!({
                "kind": "agent",
                "harness": harness,
                "model": model,
                "device": device,
            }),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Human { name, device } if name.is_empty() => device.clone(),
            Self::Human { name, .. } => name.clone(),
            Self::Agent { harness, model, .. } if model.is_empty() => harness.clone(),
            Self::Agent { model, .. } => model.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Doc {
    pub key: String,
    pub id: String,
    pub title: String,
    pub description: String,
    pub tags: Vec<String>,
    pub scope: String,
    pub links: Vec<Link>,
    pub created: String,
    pub updated: String,
    pub created_by: Option<Actor>,
    pub updated_by: Option<Actor>,
    pub body: String,
    raw: String,
    meta: Map<String, Value>,
}

#[derive(Debug)]
pub struct Conflict(pub Box<Doc>);

impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The note changed on disk. Reload it and try again.")
    }
}

impl std::error::Error for Conflict {}

#[derive(Debug, Clone, Default)]
pub struct Vault {
    pub docs: Vec<Doc>,
    pub folders: Vec<String>,
    pub vaults: Vec<atrix_client::vaults::Vault>,
    pub remote: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub title: String,
    pub description: String,
    pub tags: Vec<String>,
    pub scope: String,
    pub links: Vec<Link>,
    pub created: String,
    pub updated: String,
    pub body: String,
}

pub(super) fn guard(root: &Path, key: &str) -> anyhow::Result<()> {
    atrix_client::vaults::guard(root, key)
}

pub fn root(data_dir: &Path) -> PathBuf {
    (atrix_client::replica::NOTES.root)(data_dir)
}

pub fn load(root: &Path) -> Vault {
    let mut vault = Vault::default();
    if let Err(error) = atrix_client::vaults::migrate(root) {
        log::warn!("cannot prepare the vaults: {error:#}");
    }
    walk(root, "", &mut vault);
    vault.docs.sort_by(|a, b| a.key.cmp(&b.key));
    vault.folders.sort();
    vault.vaults = atrix_client::vaults::list(root);
    vault.remote = atrix_client::replica::remote_folders(root);

    vault
}

pub struct Disk {
    pub pulse: u64,
    pub vault: Vault,
    pub trash: Vec<Trashed>,
}

pub fn read(root: &Path) -> Disk {
    let pulse = pulse(root);

    Disk {
        pulse,
        vault: load(root),
        trash: trashed(root),
    }
}

pub fn changed(root: &Path, known: u64) -> Option<Disk> {
    (pulse(root) != known).then(|| read(root))
}

fn pulse(root: &Path) -> u64 {
    let mut hasher = DefaultHasher::new();
    beat(root, &mut hasher);

    hasher.finish()
}

fn beat(dir: &Path, hasher: &mut DefaultHasher) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let name = entry.file_name();
        if !metadata.is_dir() {
            (name, metadata.len(), metadata.modified().ok()).hash(hasher);
        } else if name == TRASH || !name.to_string_lossy().starts_with('.') {
            name.hash(hasher);
            beat(&entry.path(), hasher);
        }
    }
}

fn walk(dir: &Path, prefix: &str, vault: &mut Vault) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let key = format!("{prefix}{name}");
        let path = entry.path();

        if path.is_dir() {
            vault.folders.push(key.clone());
            walk(&path, &format!("{key}/"), vault);
        } else if name.ends_with(DOCUMENT)
            && let Ok(text) = std::fs::read_to_string(&path)
            && let Some(doc) = parse(&key, text, &path)
        {
            vault.docs.push(doc);
        }
    }
}

fn stamp(time: SystemTime) -> Option<String> {
    let at = jiff::Timestamp::try_from(time).ok()?;

    Some(
        at.to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime(STAMP)
            .to_string(),
    )
}

fn file_times(path: &Path) -> (String, String) {
    let metadata = std::fs::metadata(path).ok();
    let modified = metadata
        .as_ref()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(stamp);
    let created = metadata
        .as_ref()
        .and_then(|metadata| metadata.created().ok())
        .and_then(stamp)
        .or_else(|| modified.clone());

    (created.unwrap_or_else(now), modified.unwrap_or_else(now))
}

fn parse(key: &str, raw: String, path: &Path) -> Option<Doc> {
    let text = raw.replace("\r\n", "\n");
    let rest = text.strip_prefix(FENCE)?;
    let (yaml, body) = match rest.strip_prefix(FENCE) {
        Some(body) => ("", body),
        None => {
            let end = rest.find(FENCE_END)?;
            (&rest[..end], &rest[end + FENCE_END.len()..])
        }
    };
    let meta: Map<String, Value> = serde_saphyr::from_str(yaml).ok()?;
    let id = text_of(&meta, "id")?;
    let title = text_of(&meta, "title")?;
    let (born, modified) = file_times(path);

    Some(Doc {
        key: key.to_owned(),
        id,
        title,
        description: text_of(&meta, "description").unwrap_or_default(),
        tags: list_of(&meta, "tags"),
        scope: text_of(&meta, "scope").unwrap_or_else(|| "network".to_owned()),
        links: links_of(&meta),
        created: text_of(&meta, "created_at").unwrap_or(born),
        updated: text_of(&meta, "updated_at").unwrap_or(modified),
        created_by: meta.get("created_by").and_then(Actor::parse),
        updated_by: meta.get("updated_by").and_then(Actor::parse),
        body: body.to_owned(),
        raw,
        meta,
    })
}

fn text_of(meta: &Map<String, Value>, key: &str) -> Option<String> {
    meta.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn list_of(meta: &Map<String, Value>, key: &str) -> Vec<String> {
    meta.get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn links_of(meta: &Map<String, Value>) -> Vec<Link> {
    let Some(items) = meta.get("links").and_then(Value::as_array) else {
        return Vec::new();
    };

    items
        .iter()
        .filter_map(|item| {
            Some(Link {
                to: item.get("to")?.as_str()?.to_owned(),
                rel: item.get("rel")?.as_str()?.to_owned(),
            })
        })
        .collect()
}

pub fn mentions(body: &str) -> Vec<(String, Option<String>)> {
    let mut found = Vec::new();
    let mut rest = body;

    while let Some(start) = rest.find("[[kg_") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("]]") else {
            break;
        };
        let inner = &after[..end];
        let (id, alias) = match inner.split_once('|') {
            Some((id, alias)) => (id, Some(alias.to_owned())),
            None => (inner, None),
        };
        if !id.contains(char::is_whitespace) {
            found.push((id.to_owned(), alias));
        }
        rest = &after[end + 2..];
    }

    found
}

impl Doc {
    pub fn edges(&self) -> Vec<Link> {
        let mut seen = HashSet::new();
        let mentioned = mentions(&self.body).into_iter().map(|(to, _)| Link {
            to,
            rel: MENTIONS.to_owned(),
        });

        self.links
            .iter()
            .cloned()
            .chain(mentioned)
            .filter(|link| link.to != self.id && seen.insert(link.clone()))
            .collect()
    }

    pub fn folder(&self) -> &str {
        self.key.rsplit_once('/').map_or("", |(folder, _)| folder)
    }

    pub fn raw(&self) -> &str {
        &self.raw
    }

    pub fn edited(&self, edit: Edit) -> Self {
        Self {
            title: edit.title,
            description: edit.description,
            tags: edit.tags,
            scope: edit.scope,
            links: edit.links,
            created: edit.created,
            updated: edit.updated,
            body: edit.body,
            ..self.clone()
        }
    }

    pub fn edit(&self) -> Edit {
        Edit {
            title: self.title.clone(),
            description: self.description.clone(),
            tags: self.tags.clone(),
            scope: self.scope.clone(),
            links: self.links.clone(),
            created: self.created.clone(),
            updated: self.updated.clone(),
            body: self.body.clone(),
        }
    }
}

impl Edit {
    pub fn onto(self, base: &Self, next: &Doc) -> Self {
        fn pick<T: PartialEq + Clone>(mine: T, base: &T, next: &T) -> T {
            if mine == *base { next.clone() } else { mine }
        }

        Self {
            title: pick(self.title, &base.title, &next.title),
            description: pick(self.description, &base.description, &next.description),
            tags: pick(self.tags, &base.tags, &next.tags),
            scope: pick(self.scope, &base.scope, &next.scope),
            links: pick(self.links, &base.links, &next.links),
            created: pick(self.created, &base.created, &next.created),
            updated: pick(self.updated, &base.updated, &next.updated),
            body: pick(self.body, &base.body, &next.body),
        }
    }
}

pub fn linked_markdown(body: &str, lookup: impl Fn(&str) -> Option<(String, String)>) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;

    while let Some(start) = rest.find("[[") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("]]").filter(|end| !after[..*end].contains('\n')) else {
            break;
        };
        let inner = &after[..end];
        let (target, alias) = inner.split_once('|').unwrap_or((inner, ""));
        out.push_str(&rest[..start]);
        match lookup(target.trim()) {
            Some((id, title)) => {
                let label = if alias.is_empty() {
                    title
                } else {
                    alias.to_owned()
                };
                out.push_str(&format!("[{label}]({id})"));
            }
            None => out.push_str(&rest[start..start + 4 + end]),
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);

    out
}

pub(super) fn now() -> String {
    jiff::ZonedDateTime::now().strftime(STAMP).to_string()
}

fn checked(stamp: &str) -> anyhow::Result<String> {
    let stamp = stamp.trim();
    if stamp.parse::<jiff::Timestamp>().is_err() {
        bail!("Enter the time as ISO 8601, like 2026-01-31T09:30:00+09:00.");
    }

    Ok(stamp.to_owned())
}

fn serialize(meta: &Map<String, Value>, body: &str) -> anyhow::Result<String> {
    let yaml = serde_saphyr::to_string(meta).context("cannot write the properties")?;
    let yaml = if yaml.ends_with('\n') {
        yaml
    } else {
        format!("{yaml}\n")
    };

    Ok(format!("{FENCE}{yaml}---\n{body}"))
}

pub fn save(root: &Path, doc: &Doc, edit: Edit, actor: &Actor) -> anyhow::Result<Doc> {
    write(root, doc, edit, actor, false)
}

pub fn replace(root: &Path, doc: &Doc, edit: Edit, actor: &Actor) -> anyhow::Result<Doc> {
    write(root, doc, edit, actor, true)
}

pub fn revert(root: &Path, doc: &Doc, version: &Version, actor: &Actor) -> anyhow::Result<Doc> {
    let edit = Edit {
        created: doc.created.clone(),
        updated: doc.updated.clone(),
        ..version.doc.edit()
    };

    replace(root, doc, edit, actor)
}

pub fn revive(root: &Path, doc: &Doc, edit: Edit, actor: &Actor) -> anyhow::Result<Doc> {
    guard(root, &doc.key)?;
    let dir = root.join(doc.folder());
    std::fs::create_dir_all(&dir).context("cannot restore the note")?;
    let file = doc.key.rsplit('/').next().unwrap_or(&doc.key);
    let name = free_name(&dir, file.trim_end_matches(DOCUMENT))?;
    let text = compose(doc, edit, actor)?.unwrap_or_else(|| doc.raw.clone());
    let back = borrowed(&join(doc.folder(), &name), text).context("cannot restore the note")?;

    touch(root, back, actor)
}

fn write(root: &Path, doc: &Doc, edit: Edit, actor: &Actor, force: bool) -> anyhow::Result<Doc> {
    guard(root, &doc.key)?;
    let path = root.join(&doc.key);
    let current = std::fs::read_to_string(&path).context("cannot read the note")?;
    if current != doc.raw {
        return Err(match parse(&doc.key, current, &path) {
            Some(theirs) => Conflict(Box::new(theirs)).into(),
            None => anyhow!("The note on disk has broken properties. Fix the file and reload."),
        });
    }

    let Some(text) = compose(doc, edit, actor)? else {
        return Ok(doc.clone());
    };
    archive::keep(root, doc, (!force).then_some(actor))?;
    let temp = path.with_file_name(format!(".{}.tmp", doc.key.replace('/', "_")));
    std::fs::write(&temp, &text)
        .and_then(|()| std::fs::rename(&temp, &path))
        .context("cannot save the note")?;

    parse(&doc.key, text, &path).context("cannot read the saved note")
}

pub fn borrowed(key: &str, text: String) -> Option<Doc> {
    parse(key, text, Path::new(""))
}

pub fn compose(doc: &Doc, edit: Edit, actor: &Actor) -> anyhow::Result<Option<String>> {
    let before = doc.edit();
    let content = Edit {
        created: before.created.clone(),
        updated: before.updated.clone(),
        ..edit.clone()
    } != before;
    let missing = !doc.meta.contains_key("created_at");
    if edit == before && !missing {
        return Ok(None);
    }

    let mut meta = doc.meta.clone();
    meta.insert("title".into(), edit.title.into());
    meta.insert("description".into(), edit.description.into());
    meta.insert("tags".into(), json!(edit.tags));
    meta.insert("scope".into(), edit.scope.into());
    meta.insert(
        "links".into(),
        Value::Array(
            edit.links
                .iter()
                .map(|link| json!({ "to": link.to, "rel": link.rel }))
                .collect(),
        ),
    );
    if missing || edit.created != before.created {
        meta.insert("created_at".into(), checked(&edit.created)?.into());
    }
    if content {
        meta.insert("updated_at".into(), now().into());
        meta.insert("updated_by".into(), actor.to_value());
    } else if edit.updated != before.updated {
        meta.insert("updated_at".into(), checked(&edit.updated)?.into());
    }

    serialize(&meta, &edit.body).map(Some)
}

pub fn named(folder: &str, title: &str) -> String {
    join(folder, &format!("{}{DOCUMENT}", clean(title)))
}

fn forbidden(c: char) -> bool {
    matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
}

fn clean(title: &str) -> String {
    let base: String = title.chars().filter(|c| !forbidden(*c)).collect();

    match base.trim().trim_start_matches('.').trim() {
        "" => "Untitled".to_owned(),
        base => base.to_owned(),
    }
}

fn free_name(dir: &Path, base: &str) -> anyhow::Result<String> {
    (1..)
        .map(|n| match n {
            1 => format!("{base}{DOCUMENT}"),
            n => format!("{base} {n}{DOCUMENT}"),
        })
        .find(|name| !dir.join(name).exists())
        .context("no free name")
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}/{name}")
    }
}

fn folder_name(name: &str) -> anyhow::Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.starts_with('.') || name.chars().any(forbidden) {
        bail!(
            "A folder name cannot start with a dot or hold / \\ : * ? \" < > |. Choose another name."
        );
    }

    Ok(name)
}

pub fn create_folder(root: &Path, parent: &str, name: &str) -> anyhow::Result<String> {
    guard(root, &format!("{parent}/"))?;
    let name = folder_name(name)?;
    let path = join(parent, name);
    let dir = root.join(&path);
    if dir.exists() {
        bail!("A folder named {name} already exists. Choose another name.");
    }
    std::fs::create_dir_all(dir).context("cannot create the folder")?;

    Ok(path)
}

pub fn rename_folder(root: &Path, path: &str, name: &str, actor: &Actor) -> anyhow::Result<String> {
    guard(root, &format!("{path}/"))?;
    let name = folder_name(name)?;
    let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
    let target = join(parent, name);
    if target == path {
        return Ok(target);
    }
    let (from, to) = (root.join(path), root.join(&target));
    if to.exists() && !same_file(&from, &to) {
        bail!("A folder named {name} already exists. Choose another name.");
    }
    std::fs::rename(from, to).context("cannot rename the folder")?;
    let nested = format!("{target}/");
    let mut docs = Vec::new();
    for doc in load(root).docs {
        docs.push(if doc.key.starts_with(&nested) {
            touch(root, doc, actor)?
        } else {
            doc
        });
    }
    relink(root, docs, path, &target, actor);

    Ok(target)
}

fn sweep(dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if entry.path().is_dir() {
                sweep(&entry.path());
            }
        }
    }
    let _ = std::fs::remove_dir(dir);
}

pub fn delete_folder(root: &Path, path: &str, docs: &[Doc]) -> anyhow::Result<()> {
    guard(root, &format!("{path}/"))?;
    let nested = format!("{path}/");
    for doc in docs.iter().filter(|doc| doc.key.starts_with(&nested)) {
        trash(root, doc)?;
    }
    let dir = root.join(path);
    sweep(&dir);
    if dir.exists() {
        let slot = root
            .join(TRASH)
            .join(ulid::Ulid::generate().to_string())
            .join(path);
        if let Some(parent) = slot.parent() {
            std::fs::create_dir_all(parent).context("cannot delete the folder")?;
        }
        std::fs::rename(dir, slot).context("cannot delete the folder")?;
    }

    Ok(())
}

pub fn move_doc(root: &Path, doc: &Doc, folder: &str, actor: &Actor) -> anyhow::Result<Doc> {
    guard(root, &doc.key)?;
    guard(root, &format!("{folder}/"))?;
    if doc.folder() == folder {
        return Ok(doc.clone());
    }
    let dir = root.join(folder);
    std::fs::create_dir_all(&dir).context("cannot move the note")?;
    let file = doc.key.rsplit('/').next().unwrap_or(&doc.key);
    let name = free_name(&dir, file.trim_end_matches(DOCUMENT))?;
    std::fs::rename(root.join(&doc.key), dir.join(&name)).context("cannot move the note")?;
    let moved = Doc {
        key: join(folder, &name),
        ..doc.clone()
    };
    let moved = touch(root, moved, actor)?;
    relink(root, load(root).docs, &doc.key, &moved.key, actor);

    Ok(moved)
}

pub fn rename_doc(root: &Path, doc: &Doc, title: &str, actor: &Actor) -> anyhow::Result<Doc> {
    guard(root, &doc.key)?;
    let edit = Edit {
        title: title.trim().to_owned(),
        ..doc.edit()
    };
    let saved = save(root, doc, edit, actor)?;
    let base = clean(title);
    let wanted = format!("{base}{DOCUMENT}");
    if saved.key.rsplit('/').next() == Some(wanted.as_str()) {
        return Ok(saved);
    }
    let folder = saved.folder().to_owned();
    let dir = root.join(&folder);
    let old = root.join(&saved.key);
    let name = if same_file(&old, &dir.join(&wanted)) {
        wanted
    } else {
        free_name(&dir, &base)?
    };
    std::fs::rename(old, dir.join(&name)).context("cannot rename the note")?;
    let key = join(&folder, &name);
    relink(root, load(root).docs, &saved.key, &key, actor);

    Ok(Doc { key, ..saved })
}

fn touch(root: &Path, doc: Doc, actor: &Actor) -> anyhow::Result<Doc> {
    let mut meta = doc.meta.clone();
    meta.insert("updated_at".into(), now().into());
    meta.insert("updated_by".into(), actor.to_value());
    let text = serialize(&meta, &doc.body)?;
    let path = root.join(&doc.key);
    let temp = path.with_file_name(format!(".{}.tmp", doc.key.replace('/', "_")));
    std::fs::write(&temp, &text)
        .and_then(|()| std::fs::rename(&temp, &path))
        .context("cannot save the note")?;

    parse(&doc.key, text, &path).context("cannot read the saved note")
}

fn fresh(title: &str, actor: &Actor) -> anyhow::Result<String> {
    let stamp = now();
    let mut meta = Map::new();
    meta.insert("title".into(), title.into());
    meta.insert("description".into(), "".into());
    meta.insert("tags".into(), json!([]));
    meta.insert("scope".into(), "network".into());
    meta.insert("links".into(), json!([]));
    meta.insert("id".into(), format!("kg_{}", ulid::Ulid::generate()).into());
    meta.insert("created_at".into(), stamp.clone().into());
    meta.insert("updated_at".into(), stamp.into());
    meta.insert("base_hash".into(), Value::Null);
    meta.insert("created_by".into(), actor.to_value());
    meta.insert("updated_by".into(), actor.to_value());

    serialize(&meta, "")
}

pub fn draft(folder: &str, title: &str, actor: &Actor) -> anyhow::Result<Doc> {
    let key = named(folder, title);
    let text = fresh(title, actor)?;

    borrowed(&key, text).context("cannot read the new note")
}

pub fn create(root: &Path, folder: &str, title: &str, actor: &Actor) -> anyhow::Result<Doc> {
    guard(root, &format!("{folder}/"))?;
    if folder.split('/').any(|part| part.starts_with('.')) {
        bail!("A folder name cannot start with a dot. Choose another folder.");
    }
    let dir = if folder.is_empty() {
        root.to_path_buf()
    } else {
        root.join(folder)
    };
    std::fs::create_dir_all(&dir).context("cannot create the folder")?;

    let name = free_name(&dir, &clean(title))?;
    let key = join(folder, &name);
    let text = fresh(title, actor)?;
    let path = dir.join(&name);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut file| std::io::Write::write_all(&mut file, text.as_bytes()))
        .context("cannot create the note")?;

    parse(&key, text, &path).context("cannot read the new note")
}

fn retarget(body: &str, from: &str, to: &str) -> Option<String> {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    let mut changed = false;

    while let Some(start) = rest.find("[[") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("]]").filter(|end| !after[..*end].contains('\n')) else {
            break;
        };
        let inner = &after[..end];
        let (target, alias) = inner
            .split_once('|')
            .map_or((inner, None), |(t, a)| (t, Some(a)));
        let target = target.trim();
        let path = target.strip_suffix(DOCUMENT).unwrap_or(target);
        let head = path
            .get(..from.len())
            .filter(|head| head.eq_ignore_ascii_case(from));
        let tail = &path[head.map_or(0, str::len)..];
        out.push_str(&rest[..start + 2]);
        if head.is_some() && (tail.is_empty() || tail.starts_with('/')) {
            out.push_str(to);
            out.push_str(tail);
            if let Some(alias) = alias {
                out.push('|');
                out.push_str(alias);
            }
            changed = true;
        } else {
            out.push_str(inner);
        }
        out.push_str("]]");
        rest = &after[end + 2..];
    }
    out.push_str(rest);

    changed.then_some(out)
}

fn relink(root: &Path, docs: Vec<Doc>, from: &str, to: &str, actor: &Actor) {
    let from = from.strip_suffix(DOCUMENT).unwrap_or(from);
    let to = to.strip_suffix(DOCUMENT).unwrap_or(to);
    if from.eq_ignore_ascii_case(to) {
        return;
    }
    for doc in docs {
        let Some(body) = retarget(&doc.body, from, to) else {
            continue;
        };
        let edit = Edit { body, ..doc.edit() };
        if let Err(error) = save(root, &doc, edit, actor) {
            log::debug!("cannot relink {}: {error:#}", doc.key);
        }
    }
}
