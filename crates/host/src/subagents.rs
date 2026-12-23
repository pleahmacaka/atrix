use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use atrix_client::subagent::{Step, Thread};
use serde_json::Value;
use tokio::task::spawn_blocking;

use crate::tail::Tail;
use crate::{Host, Key};

const STALE: Duration = Duration::from_secs(300);

const LOOKBACK: u64 = 4 << 20;

const HUSH: Duration = Duration::from_secs(10);

const ENDINGS: [&str; 3] = [
    "<status>completed</status>",
    "<status>killed</status>",
    "<status>failed</status>",
];

static SCANS: LazyLock<Mutex<HashMap<String, (u64, bool)>>> = LazyLock::new(Default::default);

const TITLE_LIMIT: usize = 120;

const SUMMARY_KEYS: [&str; 9] = [
    "description",
    "command",
    "cmd",
    "file_path",
    "path",
    "pattern",
    "query",
    "url",
    "prompt",
];

type Reader = fn(&mut Fold, &Value);

#[derive(Default)]
struct Fold {
    tail: Tail,
    thread: Thread,
    tools: HashMap<String, usize>,
    handbacks: Vec<String>,
}

type Folds = HashMap<PathBuf, (Instant, Arc<Mutex<Fold>>)>;

static FOLDS: LazyLock<Mutex<Folds>> = LazyLock::new(Default::default);

type Launched = HashMap<(PathBuf, String), (PathBuf, String)>;

static LAUNCHED: LazyLock<Mutex<Launched>> = LazyLock::new(Default::default);

impl Host {
    pub(crate) async fn subagent(
        &self,
        (harness, session): Key,
        agent: String,
        hint: String,
        brief: bool,
    ) -> anyhow::Result<String> {
        let kind = tackroom::split(&harness).0.to_owned();
        let owner = if kind == "codex" { &agent } else { &session };
        let Some(path) = self.transcript(&harness, owner).await else {
            return Ok("null".to_owned());
        };
        let thread = spawn_blocking(move || read(&kind, path, &agent, &hint, brief)).await?;

        Ok(serde_json::to_string(&thread)?)
    }
}

fn read(kind: &str, transcript: PathBuf, agent: &str, hint: &str, brief: bool) -> Option<Thread> {
    let (path, name, mut thread) = match kind {
        "claude-code" => {
            let (path, name) = claude_file(&transcript, agent, hint)?;
            let info = meta(&path);
            let over = info["finished"].as_bool() == Some(true)
                || info["stoppedByUser"].as_bool() == Some(true)
                || idle(&path) > STALE;
            let mut thread = if brief && over {
                Thread::default()
            } else {
                folded(&path, Fold::claude)
            };
            thread.kind = info["agentType"].as_str().map(str::to_owned);
            thread.done |= over || idle(&path) > HUSH && notified(&transcript, agent);
            (path, name, thread)
        }
        "codex" => {
            let thread = if brief && idle(&transcript) > STALE {
                Thread::default()
            } else {
                folded(&transcript, Fold::codex)
            };
            (transcript, agent.to_owned(), thread)
        }
        _ => return None,
    };
    thread.agent = Some(name);
    if brief {
        thread.steps.clear();
    }
    settle(&mut thread, &path);

    Some(thread)
}

fn folded(path: &Path, reader: Reader) -> Thread {
    let fold = {
        let mut folds = crate::lock(&FOLDS);
        folds.retain(|_, (used, _)| used.elapsed() < STALE);
        let (used, fold) = folds
            .entry(path.to_owned())
            .or_insert_with(|| (Instant::now(), Arc::default()));
        *used = Instant::now();

        fold.clone()
    };
    let mut fold = crate::lock(&fold);
    let growth = fold.tail.growth(path);
    if growth.as_ref().is_ok_and(|growth| growth.is_eq()) {
        return fold.thread.clone();
    }
    if growth.is_ok_and(Ordering::is_lt) {
        *fold = Fold::default();
    }

    let mut tail = std::mem::take(&mut fold.tail);
    let read = tail.read(path, u64::MAX, |line| {
        if let Ok(line) = serde_json::from_slice(line) {
            reader(&mut fold, &line);
        }
    });
    fold.tail = tail;
    if let Err(error) = read {
        log::debug!("cannot read {}: {error}", path.display());
    }

    fold.thread.clone()
}

fn meta(transcript: &Path) -> Value {
    std::fs::read_to_string(transcript.with_extension("meta.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn settle(thread: &mut Thread, path: &Path) {
    let Ok(meta) = path.metadata() else {
        return;
    };
    let modified = meta.modified().ok();
    let born = meta.created().ok();
    let quiet = modified
        .and_then(|at| SystemTime::now().duration_since(at).ok())
        .is_some_and(|idle| idle > STALE);
    thread.done |= quiet;

    if !thread.done {
        // the answer of a quiet thread has to stay the same, or its steps travel again on every poll
        thread.started = born
            .and_then(|born| born.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|since| since.as_secs());
        return;
    }

    thread.seconds = born
        .zip(modified)
        .and_then(|(born, end)| end.duration_since(born).ok())
        .map(|took| took.as_secs());
}

fn idle(path: &Path) -> Duration {
    path.metadata()
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|at| SystemTime::now().duration_since(at).ok())
        .unwrap_or_default()
}

fn notified(parent: &Path, key: &str) -> bool {
    let Ok(len) = parent.metadata().map(|meta| meta.len()) else {
        return false;
    };
    let Ok(mut scans) = SCANS.lock() else {
        return false;
    };
    let scan = scans
        .entry(key.to_owned())
        .or_insert((len.saturating_sub(LOOKBACK), false));
    if scan.1 || len <= scan.0 {
        return scan.1;
    }
    let Ok(mut file) = File::open(parent) else {
        return false;
    };
    if file.seek(SeekFrom::Start(scan.0)).is_err() {
        return false;
    }

    let id = format!("<tool-use-id>{key}</tool-use-id>");
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) if !line.ends_with('\n') => break,
            Ok(read) => scan.0 += read as u64,
        }
        if line.contains(&id) && ENDINGS.iter().any(|ending| line.contains(ending)) {
            scan.1 = true;
            break;
        }
    }

    scan.1
}

fn claude_file(parent: &Path, key: &str, hint: &str) -> Option<(PathBuf, String)> {
    let dir = parent.with_extension("").join("subagents");
    let slot = (dir.clone(), key.to_owned());
    let known = crate::lock(&LAUNCHED).get(&slot).cloned();
    if let Some(known) = known.filter(|(path, _)| path.is_file()) {
        return Some(known);
    }
    let seen: HashSet<PathBuf> = crate::lock(&LAUNCHED)
        .iter()
        .filter(|((parent, _), _)| *parent == dir)
        .map(|(_, (path, _))| path.clone())
        .collect();
    let hint = hint.trim();
    let mut found = None;
    let mut guessed: Option<(SystemTime, PathBuf, String)> = None;

    for path in std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| !seen.contains(path))
    {
        let Some(name) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix("agent-"))
            .and_then(|name| name.strip_suffix(".jsonl"))
        else {
            continue;
        };
        let name = name.to_owned();
        let launched = meta(&path)["toolUseId"].as_str().map(str::to_owned);

        match launched {
            Some(id) => {
                if id == key {
                    found = Some((path.clone(), name.clone()));
                }
                crate::lock(&LAUNCHED).insert((dir.clone(), id), (path, name));
            }
            None if found.is_some() || hint.is_empty() || !opens_with(&path, hint) => {}
            None => {
                let modified = path
                    .metadata()
                    .and_then(|meta| meta.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                if guessed.as_ref().is_none_or(|(at, ..)| modified > *at) {
                    guessed = Some((modified, path, name));
                }
            }
        }
    }

    found.or_else(|| guessed.map(|(_, path, name)| (path, name)))
}

fn opens_with(path: &Path, hint: &str) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let Some(Ok(first)) = BufReader::new(file).lines().next() else {
        return false;
    };
    let Ok(first) = serde_json::from_str::<Value>(&first) else {
        return false;
    };

    let content = &first["message"]["content"];
    let text = match content {
        Value::String(text) => text.as_str(),
        _ => content
            .as_array()
            .and_then(|blocks| blocks.iter().find_map(|block| block["text"].as_str()))
            .unwrap_or_default(),
    };

    text.contains(hint)
}

impl Fold {
    fn claude(&mut self, line: &Value) {
        let Self {
            thread,
            tools,
            handbacks,
            ..
        } = self;
        let role = line["type"].as_str().unwrap_or_default();
        let content = &line["message"]["content"];
        if line["origin"]["kind"].as_str() == Some("coordinator") {
            if let Some(text) = content.as_str().and_then(relayed) {
                thread.done = false;
                thread.steps.push(Step::Relayed(text));
            }
            return;
        }
        if !matches!(role, "user" | "assistant") || line["isMeta"].as_bool() == Some(true) {
            return;
        }

        if role == "assistant" {
            let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
            let mut called = false;
            for block in blocks {
                match block["type"].as_str() {
                    Some("text") => push_text(&mut thread.steps, true, block["text"].as_str()),
                    Some("tool_use") => {
                        called = true;
                        let id = block["id"].as_str().unwrap_or_default().to_owned();
                        let name = block["name"].as_str().unwrap_or_default();
                        if name == "SubagentHandback" {
                            handbacks.push(id);
                            push_text(&mut thread.steps, true, block["input"]["message"].as_str());
                            continue;
                        }
                        tools.insert(id.clone(), thread.steps.len());
                        thread.steps.push(Step::Tool {
                            id,
                            title: label(name, &block["input"]),
                            done: false,
                        });
                    }
                    _ => {}
                }
            }
            let stop = line["message"]["stop_reason"].as_str();
            thread.done = !called
                && matches!(
                    stop,
                    Some("end_turn" | "stop_sequence" | "max_tokens" | "refusal")
                );
            return;
        }

        thread.done = false;
        match content {
            Value::String(text) => push_text(&mut thread.steps, false, Some(text)),
            Value::Array(blocks) => {
                for block in blocks {
                    match block["type"].as_str() {
                        Some("text") => push_text(&mut thread.steps, false, block["text"].as_str()),
                        Some("tool_result") => {
                            let id = block["tool_use_id"].as_str().unwrap_or_default();
                            thread.done |= handbacks.iter().any(|handback| handback == id);
                            if let Some(Step::Tool { done, .. }) =
                                tools.get(id).and_then(|&at| thread.steps.get_mut(at))
                            {
                                *done = true;
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn codex(&mut self, line: &Value) {
        let Self { thread, tools, .. } = self;
        let payload = &line["payload"];
        let kind = payload["type"].as_str().unwrap_or_default();
        match line["type"].as_str() {
            Some("event_msg") => match kind {
                "task_started" => thread.done = false,
                "task_complete" | "turn_aborted" => thread.done = true,
                _ => {}
            },
            Some("response_item") => match kind {
                "message" => {
                    let agent = payload["role"].as_str() == Some("assistant");
                    if !agent && payload["role"].as_str() != Some("user") {
                        return;
                    }
                    let blocks = payload["content"].as_array().map(Vec::as_slice);
                    for block in blocks.unwrap_or_default() {
                        push_text(&mut thread.steps, agent, block["text"].as_str());
                    }
                }
                "function_call" | "custom_tool_call" | "local_shell_call" => {
                    let id = payload["call_id"].as_str().unwrap_or_default().to_owned();
                    let input = match &payload["arguments"] {
                        Value::String(text) => serde_json::from_str(text).unwrap_or_default(),
                        _ => payload["input"].clone(),
                    };
                    let name = payload["name"].as_str().unwrap_or("shell");
                    tools.insert(id.clone(), thread.steps.len());
                    thread.steps.push(Step::Tool {
                        id,
                        title: label(name, &input),
                        done: false,
                    });
                }
                "function_call_output" | "custom_tool_call_output" => {
                    let id = payload["call_id"].as_str().unwrap_or_default();
                    if let Some(Step::Tool { done, .. }) =
                        tools.get(id).and_then(|&at| thread.steps.get_mut(at))
                    {
                        *done = true;
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
}

fn relayed(text: &str) -> Option<String> {
    let (_, body) = text.split_once('\n')?;
    let body = match body.rsplit_once("\n\n") {
        Some((message, tail)) if tail.starts_with("Address this") => message,
        _ => body,
    };
    let body = body.trim();

    (!body.is_empty()).then(|| body.to_owned())
}

fn push_text(steps: &mut Vec<Step>, agent: bool, text: Option<&str>) {
    let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) else {
        return;
    };
    if text.starts_with('<') && !agent {
        return;
    }

    match steps.last_mut() {
        Some(Step::Agent(last)) if agent => {
            last.push_str("\n\n");
            last.push_str(text);
        }
        _ if agent => steps.push(Step::Agent(text.to_owned())),
        _ => steps.push(Step::User(text.to_owned())),
    }
}

fn label(name: &str, input: &Value) -> String {
    let summary = SUMMARY_KEYS.iter().find_map(|key| match &input[*key] {
        Value::String(text) => Some(text.clone()),
        Value::Array(parts) => Some(
            parts
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" "),
        ),
        _ => None,
    });
    let title = match summary {
        Some(summary) => format!("{name} {}", summary.lines().next().unwrap_or_default()),
        None => name.to_owned(),
    };

    match title.char_indices().nth(TITLE_LIMIT) {
        Some((at, _)) => format!("{}…", &title[..at]),
        None => title,
    }
}
