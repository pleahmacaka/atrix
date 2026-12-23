use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Result, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use atrix_client::SessionEntry;
use serde_json::Value;

pub(crate) const ID: &str = "claude-code";

const WINDOW: u64 = 64 << 10;

const TITLE: usize = 256;

const RECENT: u64 = 1 << 20;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Seen {
    path: PathBuf,
    size: u64,
    pub modified: SystemTime,
}

pub(crate) type Files = HashMap<String, Seen>;

pub(crate) fn files(projects: &Path) -> Files {
    std::fs::read_dir(projects)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|project| std::fs::read_dir(project.path()).ok())
        .flat_map(Iterator::flatten)
        .filter_map(|file| {
            let path = file.path();
            path.extension().filter(|ext| *ext == "jsonl")?;
            let id = path.file_stem()?.to_str()?.to_owned();
            let meta = file.metadata().ok()?;
            let seen = Seen {
                size: meta.len(),
                modified: meta.modified().ok()?,
                path,
            };

            Some((id, seen))
        })
        .collect()
}

pub(crate) fn entries(harness: &str, files: &[(String, Seen)]) -> Vec<SessionEntry> {
    let threads = std::thread::available_parallelism().map_or(4, usize::from);
    let parts: Vec<_> = files.chunks(files.len().div_ceil(threads).max(1)).collect();

    crate::agents::parallel(&parts, |part| {
        part.iter()
            .filter_map(|(id, seen)| entry(harness, id, seen))
            .collect::<Vec<_>>()
    })
    .into_iter()
    .flatten()
    .flatten()
    .collect()
}

fn entry(harness: &str, id: &str, seen: &Seen) -> Option<SessionEntry> {
    let (head, tail) = ends(&seen.path).ok()?;
    let (head, tail) = (records(&head), records(&tail));
    if head.first()?["isSidechain"].as_bool() == Some(true) {
        return None;
    }

    let title = last(&tail, "custom-title", "customTitle")
        .or_else(|| last(&head, "custom-title", "customTitle"))
        .or_else(|| last(&tail, "ai-title", "aiTitle"))
        .or_else(|| last(&head, "ai-title", "aiTitle"))
        .or_else(|| last(&tail, "last-prompt", "lastPrompt"))
        .or_else(|| head.iter().find_map(prompt))?;
    let cwd = last(&tail, "relocated", "relocatedCwd")
        .or_else(|| head.iter().find_map(|record| record["cwd"].as_str()))?;

    Some(SessionEntry {
        harness: harness.to_owned(),
        id: id.to_owned(),
        cwd: PathBuf::from(cwd),
        title: Some(short(title)),
        updated_at: atrix_client::timestamp_of(seen.modified),
        open: false,
        live: false,
        embeds: false,
        remote: None,
    })
}

pub(crate) struct Ran {
    pub model: String,
    pub effort: Option<String>,
}

pub(crate) fn ran(path: &Path) -> Option<Ran> {
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let mut tail = Vec::new();
    file.seek(SeekFrom::Start(size.saturating_sub(RECENT)))
        .ok()?;
    file.take(RECENT).read_to_end(&mut tail).ok()?;

    tail.rsplit(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
        .filter(|record| record["type"] == "assistant")
        .find_map(|record| {
            Some(Ran {
                model: named(record["message"]["model"].as_str()?)?,
                effort: record["effort"].as_str().map(str::to_owned),
            })
        })
}

fn named(model: &str) -> Option<String> {
    let mut parts = model.strip_prefix("claude-")?.split('-');
    let family = parts.next()?;
    let version: Vec<&str> = parts.take_while(|part| part.len() <= 2).collect();

    Some(format!(
        "{}{} {}",
        family.get(..1)?.to_uppercase(),
        family.get(1..)?,
        version.join(".")
    ))
}

fn ends(path: &Path) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut head = Vec::new();
    file.by_ref().take(WINDOW).read_to_end(&mut head)?;
    let mut tail = Vec::new();
    file.seek(SeekFrom::Start(size.saturating_sub(WINDOW)))?;
    file.take(WINDOW).read_to_end(&mut tail)?;

    Ok((head, tail))
}

fn records(window: &[u8]) -> Vec<Value> {
    window
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect()
}

fn last<'a>(records: &'a [Value], kind: &str, key: &str) -> Option<&'a str> {
    records
        .iter()
        .rev()
        .filter(|record| record["type"] == kind)
        .find_map(|record| record[key].as_str().filter(|text| !text.is_empty()))
}

fn prompt(record: &Value) -> Option<&str> {
    if record["type"] != "user" || record["isMeta"].as_bool() == Some(true) {
        return None;
    }
    let content = &record["message"]["content"];

    content.as_str().or_else(|| {
        (content.as_array()?.iter())
            .filter(|block| block["type"] == "text")
            .find_map(|block| block["text"].as_str())
    })
}

fn short(title: &str) -> String {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.chars().count() <= TITLE {
        return title;
    }

    title.chars().take(TITLE - 1).chain(['…']).collect()
}
