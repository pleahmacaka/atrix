use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use atrix_client::{Hit, SessionEntry, find_all};

use crate::{SEARCH_LIMIT, SNIPPET_AFTER, SNIPPET_BEFORE};

fn transcripts() -> HashMap<String, PathBuf> {
    let mut files = HashMap::new();
    let Some(home) = std::env::home_dir() else {
        return files;
    };

    for root in crate::profiles::homes("claude-code", &home, ".claude") {
        collect(&root.join("projects"), 1, &mut files);
    }
    for root in crate::profiles::homes("codex", &home, ".codex") {
        collect(&root.join("sessions"), 3, &mut files);
    }

    files
}

fn collect(dir: &Path, depth: usize, files: &mut HashMap<String, PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let folder = (entry.file_type())
            .is_ok_and(|kind| kind.is_dir() || kind.is_symlink() && path.is_dir());
        if folder {
            if depth > 0 {
                collect(&path, depth - 1, files);
            }
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if path.extension().is_some_and(|ext| ext == "jsonl") {
            let id = stem.rsplit_once("rollout-").map_or(stem, |(_, rest)| rest);
            let id = id.get(id.len().saturating_sub(36)..).unwrap_or(id);
            files.insert(id.to_owned(), path.clone());
        }
    }
}

fn snippet(path: &Path, query: &str) -> Option<String> {
    crate::corpus::find(path, query, |text| around(text, query))
}

fn around(text: &str, query: &str) -> Option<String> {
    let found = find_all(text, query).into_iter().next()?;
    let start = text[..found.start]
        .char_indices()
        .rev()
        .nth(SNIPPET_BEFORE)
        .map_or(0, |(at, _)| at);
    let end = text[found.end..]
        .char_indices()
        .nth(SNIPPET_AFTER)
        .map_or(text.len(), |(at, _)| found.end + at);
    let window = text[start..end].replace("\\n", " ");
    let mut words: Vec<&str> = window.split_whitespace().collect();
    let partial = |word: &str| find_all(word, query).is_empty();
    if start > 0 && words.len() > 1 && partial(words[0]) {
        words[0] = "…";
    }
    let last = words.len().saturating_sub(1);
    if end < text.len() && last > 0 && partial(words[last]) {
        words[last] = "…";
    }

    Some(words.join(" "))
}

pub(crate) fn transcript(harness: &str, id: &str) -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    let (default, inner, depth) = match tackroom::split(harness).0 {
        "claude-code" => (".claude", "projects", 1),
        "codex" => (".codex", "sessions", 3),
        _ => return None,
    };
    let name = format!("{id}.jsonl");

    crate::profiles::homes(tackroom::split(harness).0, &home, default)
        .into_iter()
        .find_map(|root| find(&root.join(inner), &name, depth))
}

fn find(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    let mut folders = Vec::new();

    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() || kind.is_symlink() && entry.path().is_dir() {
            folders.push(entry.path());
        } else if entry
            .file_name()
            .to_str()
            .is_some_and(|file| file.ends_with(name))
        {
            return Some(entry.path());
        }
    }

    (depth > 0)
        .then(|| {
            folders
                .iter()
                .find_map(|folder| find(folder, name, depth - 1))
        })
        .flatten()
}

pub(crate) async fn run(mut entries: Vec<SessionEntry>, query: String) -> Vec<Hit> {
    let found = tokio::task::spawn_blocking(move || {
        entries.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));

        hits(&entries, &query)
    })
    .await;
    tokio::spawn(crate::corpus::drop_when_idle());

    found.unwrap_or_default()
}

fn hits(entries: &[SessionEntry], query: &str) -> Vec<Hit> {
    let files = transcripts();
    let next = AtomicUsize::new(0);
    let count = AtomicUsize::new(0);
    let search = || {
        let mut found = Vec::new();
        while count.load(Ordering::Relaxed) < SEARCH_LIMIT {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some(entry) = entries.get(at) else {
                break;
            };
            let Some(snippet) = (files.get(&entry.id)).and_then(|path| snippet(path, query)) else {
                continue;
            };
            count.fetch_add(1, Ordering::Relaxed);
            let hit = Hit {
                snippet,
                harness: entry.harness.clone(),
                id: entry.id.clone(),
            };
            found.push((at, hit));
        }

        found
    };

    let threads = std::thread::available_parallelism().map_or(4, usize::from);
    let mut hits: Vec<(usize, Hit)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads.min(entries.len()))
            .map(|_| scope.spawn(search))
            .collect();

        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap_or_default())
            .collect()
    });
    hits.sort_unstable_by_key(|(at, _)| *at);
    hits.truncate(SEARCH_LIMIT);

    hits.into_iter().map(|(_, hit)| hit).collect()
}
