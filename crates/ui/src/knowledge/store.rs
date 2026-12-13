use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context as _, bail};
use serde_json::{Map, Value, json};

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

#[derive(Debug, Clone, Default)]
pub struct Vault {
    pub docs: Vec<Doc>,
    pub folders: Vec<String>,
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

pub fn root(data_dir: &Path) -> PathBuf {
    data_dir.join("kg").join("data").join("atrix-kg")
}

pub fn load(root: &Path) -> Vault {
    let mut vault = Vault::default();
    walk(root, "", &mut vault);
    vault.docs.sort_by(|a, b| a.key.cmp(&b.key));
    vault.folders.sort();

    vault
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

    pub fn version(&self) -> String {
        let mut hasher = DefaultHasher::new();
        self.raw.hash(&mut hasher);

        format!("{:016x}", hasher.finish())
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

pub fn linked_markdown(body: &str, title: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;

    while let Some(start) = rest.find("[[kg_") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("]]") else {
            break;
        };
        let inner = &after[..end];
        let (id, alias) = inner.split_once('|').unwrap_or((inner, ""));
        let label = if alias.is_empty() {
            title(id).unwrap_or_else(|| id.to_owned())
        } else {
            alias.to_owned()
        };
        out.push_str(&rest[..start]);
        out.push_str(&format!("[{label}]({id})"));
        rest = &after[end + 2..];
    }
    out.push_str(rest);

    out
}

fn now() -> String {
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
    let path = root.join(&doc.key);
    let current = std::fs::read_to_string(&path).context("cannot read the note")?;
    if current != doc.raw {
        bail!("The note changed on disk. Reload and try again.");
    }

    let before = doc.edit();
    let content = Edit {
        created: before.created.clone(),
        updated: before.updated.clone(),
        ..edit.clone()
    } != before;
    let missing = !doc.meta.contains_key("created_at");
    if edit == before && !missing {
        return Ok(doc.clone());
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

    let text = serialize(&meta, &edit.body)?;
    let temp = path.with_file_name(format!(".{}.tmp", doc.key.replace('/', "_")));
    std::fs::write(&temp, &text)
        .and_then(|()| std::fs::rename(&temp, &path))
        .context("cannot save the note")?;

    parse(&doc.key, text, &path).context("cannot read the saved note")
}

pub fn create(root: &Path, folder: &str, title: &str, actor: &Actor) -> anyhow::Result<Doc> {
    let dir = if folder.is_empty() {
        root.to_path_buf()
    } else {
        root.join(folder)
    };
    std::fs::create_dir_all(&dir).context("cannot create the folder")?;

    let base: String = title
        .chars()
        .filter(|c| !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect();
    let base = match base.trim() {
        "" => "Untitled",
        base => base,
    };
    let name = (1..)
        .map(|n| match n {
            1 => format!("{base}.md"),
            n => format!("{base} {n}.md"),
        })
        .find(|name| !dir.join(name).exists())
        .context("no free name")?;
    let key = if folder.is_empty() {
        name.clone()
    } else {
        format!("{folder}/{name}")
    };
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

    let text = serialize(&meta, "")?;
    let path = dir.join(&name);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut file| std::io::Write::write_all(&mut file, text.as_bytes()))
        .context("cannot create the note")?;

    parse(&key, text, &path).context("cannot read the new note")
}
