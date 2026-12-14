use std::collections::HashMap;
use std::path::{Path, PathBuf};

use atrix_client::{Hit, SessionEntry, find_all};

use crate::{SEARCH_LIMIT, SNIPPET_AFTER, SNIPPET_BEFORE};

pub(crate) fn transcripts() -> HashMap<String, PathBuf> {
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

    for path in entries.flatten().map(|entry| entry.path()) {
        if path.is_dir() {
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

pub(crate) fn snippet(path: &Path, query: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let lowered = query.to_ascii_lowercase();
    let holds = |text: &str| text.contains(query) || text.to_ascii_lowercase().contains(&lowered);
    if !holds(&text) {
        return None;
    }

    text.lines()
        .filter(|line| holds(line))
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find_map(|value| quote(&value, query))
}

fn quote(value: &serde_json::Value, query: &str) -> Option<String> {
    match value {
        serde_json::Value::Object(map) => {
            if map.get("type").and_then(|kind| kind.as_str()) == Some("tool_result") {
                return None;
            }
            map.iter().find_map(|(key, value)| match value {
                serde_json::Value::String(text) if key == "text" || key == "content" => {
                    around(text, query)
                }
                _ => quote(value, query),
            })
        }
        serde_json::Value::Array(items) => items.iter().find_map(|item| quote(item, query)),
        _ => None,
    }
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

pub(crate) fn transcript(id: &str) -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    let name = format!("{id}.jsonl");
    let claude = crate::profiles::homes("claude-code", &home, ".claude")
        .into_iter()
        .map(|root| (root.join("projects"), 1));
    let codex = crate::profiles::homes("codex", &home, ".codex")
        .into_iter()
        .map(|root| (root.join("sessions"), 3));

    claude
        .chain(codex)
        .find_map(|(dir, depth)| find(&dir, &name, depth))
}

fn find(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    let entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .collect();

    entries
        .iter()
        .find(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|file| file.to_str())
                    .is_some_and(|file| file.ends_with(name))
        })
        .cloned()
        .or_else(|| {
            (depth > 0)
                .then(|| {
                    entries
                        .iter()
                        .filter(|path| path.is_dir())
                        .find_map(|path| find(path, name, depth - 1))
                })
                .flatten()
        })
}

pub(crate) fn hits(entries: &[SessionEntry], query: &str) -> Vec<Hit> {
    let files = transcripts();
    let threads = std::thread::available_parallelism().map_or(4, usize::from);
    let chunk = entries.len().div_ceil(threads).max(1);
    let mut hits: Vec<Hit> = std::thread::scope(|scope| {
        let workers: Vec<_> = entries
            .chunks(chunk)
            .map(|part| {
                let files = &files;
                scope.spawn(move || {
                    part.iter()
                        .filter_map(|entry| {
                            Some(Hit {
                                snippet: snippet(files.get(&entry.id)?, query)?,
                                harness: entry.harness.clone(),
                                id: entry.id.clone(),
                            })
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap_or_default())
            .collect()
    });
    hits.truncate(SEARCH_LIMIT);

    hits
}
