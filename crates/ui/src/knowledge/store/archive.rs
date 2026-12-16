use std::path::Path;
use std::time::Duration;

use anyhow::Context as _;
use atrix_client::replica::{self, NOTES, TRASH};

use super::DOCUMENT;

use super::{Actor, Doc, free_name, join, parse, stamp, touch};

const SESSION: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq)]
pub struct Trashed {
    pub slot: String,
    pub key: String,
    pub id: String,
    pub title: String,
    pub deleted: String,
}

#[derive(Debug, Clone)]
pub struct Version {
    pub name: String,
    pub at: String,
    pub doc: Doc,
}

fn made(name: &str) -> Option<String> {
    let id: ulid::Ulid = name.trim_end_matches(DOCUMENT).parse().ok()?;

    stamp(id.datetime())
}

fn names(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by(|a, b| b.cmp(a));

    names
}

pub(super) fn keep(root: &Path, doc: &Doc, by: Option<&Actor>) -> anyhow::Result<()> {
    let Some(dir) = replica::history(root, &doc.id) else {
        return Ok(());
    };
    let recent = names(&dir)
        .first()
        .and_then(|name| name.trim_end_matches(DOCUMENT).parse::<ulid::Ulid>().ok())
        .and_then(|id| id.datetime().elapsed().ok())
        .is_some_and(|age| age < SESSION);
    if recent && by.is_some_and(|by| doc.updated_by.as_ref() == Some(by)) {
        return Ok(());
    }

    replica::keep(root, &doc.id, &doc.raw, DOCUMENT)
}

pub fn history(root: &Path, doc: &Doc) -> Vec<Version> {
    let Some(dir) = replica::history(root, &doc.id) else {
        return Vec::new();
    };

    names(&dir)
        .into_iter()
        .filter_map(|name| {
            let path = dir.join(&name);
            let text = std::fs::read_to_string(&path).ok()?;
            let at = made(&name)?;
            let doc = parse(&doc.key, text, &path)?;

            Some(Version { name, at, doc })
        })
        .collect()
}

pub fn trash(root: &Path, doc: &Doc) -> anyhow::Result<()> {
    super::guard(root, &doc.key)?;
    NOTES.trash(root, &doc.key, replica::now())
}

fn first_doc(dir: &Path, prefix: &str) -> Option<String> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let key = format!("{prefix}{name}");
        if entry.path().is_dir() {
            if let Some(found) = first_doc(&entry.path(), &format!("{key}/")) {
                return Some(found);
            }
        } else if name.ends_with(DOCUMENT) {
            return Some(key);
        }
    }

    None
}

pub fn trashed(root: &Path) -> Vec<Trashed> {
    let dir = root.join(TRASH);

    names(&dir)
        .into_iter()
        .filter_map(|slot| {
            let key = first_doc(&dir.join(&slot), "")?;
            let path = dir.join(&slot).join(&key);
            let doc = parse(&key, std::fs::read_to_string(&path).ok()?, &path)?;

            Some(Trashed {
                deleted: made(&slot)?,
                slot,
                key,
                id: doc.id,
                title: doc.title,
            })
        })
        .collect()
}

pub fn restore(root: &Path, item: &Trashed, actor: &Actor) -> anyhow::Result<Doc> {
    super::guard(root, &item.key)?;
    let slot = root.join(TRASH).join(&item.slot);
    let (folder, name) = item.key.rsplit_once('/').unwrap_or(("", &item.key));
    let dir = root.join(folder);
    std::fs::create_dir_all(&dir).context("cannot restore the note")?;
    let name = free_name(&dir, name.trim_end_matches(DOCUMENT))?;
    let path = dir.join(&name);
    std::fs::rename(slot.join(&item.key), &path).context("cannot restore the note")?;
    let _ = std::fs::remove_dir_all(&slot);
    let text = std::fs::read_to_string(&path).context("cannot read the restored note")?;
    let doc = parse(&join(folder, &name), text, &path).context("cannot read the restored note")?;

    touch(root, doc, actor)
}

pub fn purge(root: &Path, item: &Trashed) -> anyhow::Result<()> {
    std::fs::remove_dir_all(root.join(TRASH).join(&item.slot)).context("cannot delete the note")?;
    if let Some(dir) = replica::history(root, &item.id) {
        let _ = std::fs::remove_dir_all(dir);
    }

    Ok(())
}
