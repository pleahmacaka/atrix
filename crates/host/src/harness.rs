use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use acp_room::attach;
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    Implementation, InitializeRequest, ListSessionsRequest, SessionId, SessionInfo,
    SetSessionTitleRequest,
};
use agent_client_protocol::{Agent, Client, DynConnectTo, Error};
use atrix_client::SessionEntry;
use atrix_client::disk::persist;
use tackroom::Detected;
use tokio::sync::watch;

use crate::{Key, claude};

const LIST_TIMEOUT: Duration = Duration::from_secs(30);

const QUICK: Duration = Duration::from_secs(15);

const SLOW: Duration = Duration::from_secs(2 * 60);

const FRESH: Duration = Duration::from_secs(60);

const KEPT: Duration = Duration::from_secs(10 * 60);

const FOLLOWED: Duration = Duration::from_secs(60 * 60);

const BLIND: Duration = Duration::from_secs(5 * 60);

const SETTLE: Duration = Duration::from_secs(3);

const DEPTH: usize = 3;

const UNWATCHED: [&str; 3] = ["log", "logs", "cache"];

const FILE: &str = "sessions-listed.json";

const BACKOFF: u32 = 6;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Print {
    count: u64,
    newest: Option<SystemTime>,
}

enum Sight {
    Followed,
    Print(Print),
    Blind,
}

#[derive(Default)]
struct Listed {
    print: Option<Print>,
    files: claude::Files,
    at: Option<Instant>,
    pace: Duration,
    stale: bool,
    failed: u32,
    sessions: Vec<SessionEntry>,
}

impl Listed {
    fn reusable(&self, sight: &Sight, missed: bool) -> bool {
        let Some(age) = self.at.map(|at| at.elapsed()) else {
            return false;
        };
        if missed {
            return age < QUICK;
        }
        if self.failed > 0 {
            return age < FRESH * (1 << self.failed.min(BACKOFF));
        }
        let limit = match (sight, self.print) {
            (Sight::Followed, _) => return age < FOLLOWED,
            (Sight::Print(now), Some(then)) if *now == then => KEPT,
            (Sight::Print(now), Some(then)) if now.count != then.count => QUICK,
            (Sight::Print(_), Some(_)) => self.pace,
            (Sight::Print(_), None) => FRESH,
            (Sight::Blind, _) => BLIND,
        };

        !self.stale && age < limit
    }
}

static LISTED: Mutex<BTreeMap<String, Listed>> = Mutex::new(BTreeMap::new());

static JOBS: Mutex<BTreeMap<String, watch::Receiver<()>>> = Mutex::new(BTreeMap::new());

static STORE: OnceLock<PathBuf> = OnceLock::new();

pub(crate) fn restore(dir: &Path) {
    let path = dir.join(FILE);
    let stored: BTreeMap<String, Vec<SessionEntry>> = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut lists = crate::lock(&LISTED);
    for (harness, sessions) in stored {
        lists.entry(harness).or_default().sessions = sessions;
    }
    drop(lists);
    let _ = STORE.set(path);
}

fn store() {
    let Some(path) = STORE.get() else {
        return;
    };
    let lists = crate::lock(&LISTED);
    let sessions: BTreeMap<&String, &Vec<SessionEntry>> = (lists.iter())
        .map(|(harness, listed)| (harness, &listed.sessions))
        .collect();
    let written = serde_json::to_vec(&sessions)
        .map_err(std::io::Error::other)
        .and_then(|bytes| persist(path, &bytes));
    if let Err(error) = written {
        log::warn!("cannot save the session list: {error}");
    }
}

pub(crate) fn add(entry: &SessionEntry) {
    if let Some(listed) = crate::lock(&LISTED).get_mut(&entry.harness) {
        listed.stale = true;
        listed.sessions.push(entry.clone());
    }
}

fn look(id: &str, detected: &Detected) -> (Sight, Option<PathBuf>) {
    let Some(dir) = detected.install.state_dir().map(watched) else {
        return (Sight::Blind, None);
    };
    if tackroom::split(id).0 == claude::ID {
        follow(id, &dir);
        return (Sight::Followed, None);
    }

    (Sight::Print(fingerprint(&dir)), Some(dir))
}

fn follow(harness: &str, dir: &Path) {
    let files = claude::files(dir);
    let changed: Vec<_> = {
        let mut lists = crate::lock(&LISTED);
        let known = &lists.entry(harness.to_owned()).or_default().files;

        files
            .iter()
            .filter(|(id, seen)| known.get(*id) != Some(seen))
            .map(|(id, seen)| (id.clone(), seen.clone()))
            .collect()
    };
    let found = claude::entries(harness, &changed);

    let mut lists = crate::lock(&LISTED);
    let listed = lists.entry(harness.to_owned()).or_default();
    let embeds = listed.sessions.iter().any(|entry| entry.embeds);
    let gone = |entry: &SessionEntry| {
        listed.files.contains_key(&entry.id) && !files.contains_key(&entry.id)
    };
    listed.sessions.retain(|entry| !gone(entry));
    for entry in found {
        let entry = SessionEntry { embeds, ..entry };
        match (listed.sessions.iter_mut()).find(|known| known.id == entry.id) {
            Some(known) => *known = entry,
            None => listed.sessions.push(entry),
        }
    }
    listed.files = files;
}

fn fingerprint(dir: &Path) -> Print {
    let mut print = Print {
        count: 0,
        newest: None,
    };
    walk(dir, DEPTH, &mut print);

    print
}

fn watched(dir: PathBuf) -> PathBuf {
    ["projects", "sessions"]
        .iter()
        .map(|inner| dir.join(inner))
        .find(|inner| inner.is_dir())
        .unwrap_or(dir)
}

fn walk(dir: &Path, depth: usize, print: &mut Print) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        print.count += 1;
        print.newest = print.newest.max(meta.modified().ok());
        if depth > 0 && meta.is_dir() && !UNWATCHED.iter().any(|name| entry.file_name() == *name) {
            walk(&entry.path(), depth - 1, print);
        }
    }
}

fn remembered() -> Vec<SessionEntry> {
    (crate::lock(&LISTED).values())
        .flat_map(|listed| listed.sessions.clone())
        .collect()
}

pub(crate) async fn list_all(needed: Option<&Key>) -> Vec<SessionEntry> {
    // the first look at the installed harnesses takes seconds, the lists of the last run are already here
    if needed.is_none() && !crate::agents::known() {
        let sessions = remembered();
        if !sessions.is_empty() {
            return sessions;
        }
    }
    let only = needed.map(|key| key.0.clone());
    let (launchable, sights) = tokio::task::spawn_blocking(move || {
        let launchable = crate::agents::launchable();
        let asked: Vec<_> = launchable
            .iter()
            .filter(|(id, _)| only.as_ref().is_none_or(|only| only == id))
            .cloned()
            .collect();
        let sights = crate::agents::parallel(&asked, |(id, detected)| look(id, detected));

        (
            launchable,
            asked.into_iter().zip(sights).collect::<Vec<_>>(),
        )
    })
    .await
    .unwrap_or_default();

    let mut waits = Vec::new();
    for ((id, detected), sight) in &sights {
        let (sight, dir) = sight
            .as_ref()
            .map_or((&Sight::Blind, &None), |(sight, dir)| (sight, dir));
        let missed = needed.is_some_and(|key| !holds(id, &key.1));
        if needed.is_some() && !missed {
            continue;
        }
        let reusable = crate::lock(&LISTED)
            .get(id)
            .is_some_and(|listed| listed.reusable(sight, missed));
        if reusable && !(missed && job(id).is_some()) {
            continue;
        }

        let mut job = fetch(id, detected, dir.clone());
        if missed {
            // the job never sends, it only drops its side when it ends
            waits.push(async move { tokio::time::timeout(LIST_TIMEOUT, job.changed()).await });
        }
    }
    futures_util::future::join_all(waits).await;

    launchable.iter().flat_map(|(id, _)| previous(id)).collect()
}

fn job(harness: &str) -> Option<watch::Receiver<()>> {
    crate::lock(&JOBS)
        .get(harness)
        .filter(|job| job.has_changed().is_ok())
        .cloned()
}

fn fetch(id: &str, detected: &Detected, dir: Option<PathBuf>) -> watch::Receiver<()> {
    if let Some(job) = job(id) {
        return job;
    }
    let (ended, job) = watch::channel(());
    crate::lock(&JOBS).insert(id.to_owned(), job.clone());

    let (id, detected) = (id.to_owned(), detected.clone());
    tokio::spawn(async move {
        relist(id, &detected, dir).await;
        drop(ended);
    });

    job
}

async fn relist(id: String, detected: &Detected, dir: Option<PathBuf>) {
    let began = SystemTime::now();
    if let Some(listed) = crate::lock(&LISTED).get_mut(&id) {
        listed.stale = false;
    }
    let answer = match attach::spawnable(detected) {
        Ok(transport) => tokio::time::timeout(LIST_TIMEOUT, list(transport))
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("it did not answer in time"))),
        Err(error) => Err(error),
    };
    let dir = dir.filter(|_| answer.is_ok());
    let sessions = match answer {
        Ok((sessions, embeds)) => Some(
            sessions
                .into_iter()
                .map(|info| entry(&id, info, embeds))
                .collect::<Vec<_>>(),
        ),
        Err(error) => {
            log::warn!("cannot list {id} sessions: {error:#}");
            None
        }
    };

    let at = Instant::now();
    if record(&id, sessions, began, at)
        && let Err(error) = tokio::task::spawn_blocking(store).await
    {
        log::warn!("cannot save the session list: {error}");
    }
    if let Some(dir) = dir {
        tokio::spawn(settle(id, at, dir));
    }
}

fn record(id: &str, sessions: Option<Vec<SessionEntry>>, began: SystemTime, at: Instant) -> bool {
    let mut lists = crate::lock(&LISTED);
    let listed = lists.entry(id.to_owned()).or_default();
    listed.print = None;
    listed.at = Some(at);
    // the answer is older than these writes
    listed.files.retain(|_, seen| seen.modified < began);
    let Some(sessions) = sessions else {
        listed.failed += 1;
        return false;
    };

    let named = |sessions: &[SessionEntry]| -> BTreeSet<(String, Option<String>)> {
        (sessions.iter())
            .map(|entry| (entry.id.clone(), entry.title.clone()))
            .collect()
    };
    listed.pace = if named(&listed.sessions) == named(&sessions) {
        (listed.pace * 2).clamp(QUICK, SLOW)
    } else {
        QUICK
    };
    listed.failed = 0;
    let changed = listed.sessions != sessions;
    listed.sessions = sessions;

    changed
}

async fn settle(harness: String, at: Instant, dir: PathBuf) {
    tokio::time::sleep(SETTLE).await;
    let Ok(print) = tokio::task::spawn_blocking(move || fingerprint(&dir)).await else {
        return;
    };
    if let Some(listed) = crate::lock(&LISTED).get_mut(&harness)
        && listed.at == Some(at)
    {
        listed.print = Some(print);
    }
}

fn holds(harness: &str, id: &str) -> bool {
    crate::lock(&LISTED)
        .get(harness)
        .is_some_and(|listed| listed.sessions.iter().any(|entry| entry.id == id))
}

fn previous(harness: &str) -> Vec<SessionEntry> {
    crate::lock(&LISTED)
        .get(harness)
        .map(|listed| listed.sessions.clone())
        .unwrap_or_default()
}

fn entry(harness: &str, info: SessionInfo, embeds: bool) -> SessionEntry {
    SessionEntry {
        harness: harness.to_owned(),
        id: info.session_id.0.to_string(),
        cwd: info.cwd,
        title: info.title,
        updated_at: info.updated_at,
        open: false,
        live: false,
        embeds,
        remote: None,
    }
}

pub(crate) async fn retitle(harness: &str, id: &str, title: &str) -> anyhow::Result<()> {
    let transport = attach::spawnable(&crate::agents::find(harness).await?)?;
    let request = SetSessionTitleRequest::new(SessionId::new(id), title);

    Client
        .v1()
        .name("atrix")
        .connect_with(transport, async move |cx: ConnectionTo<Agent>| {
            let init = cx
                .send_request(
                    InitializeRequest::new(ProtocolVersion::V1)
                        .client_info(Implementation::new("atrix", env!("CARGO_PKG_VERSION"))),
                )
                .block_task()
                .await?;
            if init.agent_capabilities.session_capabilities.title.is_none() {
                return Err(Error::invalid_request().data("this harness cannot rename sessions"));
            }
            cx.send_request(request).block_task().await?;

            Ok(())
        })
        .await?;

    if let Some(listed) = crate::lock(&LISTED).get_mut(harness) {
        listed.stale = true;
        for entry in listed.sessions.iter_mut().filter(|entry| entry.id == id) {
            entry.title = Some(title.to_owned());
        }
    }

    Ok(())
}

async fn list(transport: DynConnectTo<Client>) -> anyhow::Result<(Vec<SessionInfo>, bool)> {
    let sessions = Client
        .v1()
        .name("atrix")
        .connect_with(transport, async move |cx: ConnectionTo<Agent>| {
            let init = cx
                .send_request(
                    InitializeRequest::new(ProtocolVersion::V1)
                        .client_info(Implementation::new("atrix", env!("CARGO_PKG_VERSION"))),
                )
                .block_task()
                .await?;
            if init.agent_capabilities.session_capabilities.list.is_none() {
                return Err(Error::invalid_request().data("this harness cannot list its sessions"));
            }

            let mut sessions = Vec::new();
            let mut cursor = None;
            loop {
                let page = cx
                    .send_request(ListSessionsRequest::new().cursor(cursor))
                    .block_task()
                    .await?;
                sessions.extend(page.sessions);
                match page.next_cursor {
                    Some(next) => cursor = Some(next),
                    None => break,
                }
            }

            Ok((
                sessions,
                init.agent_capabilities.prompt_capabilities.embedded_context,
            ))
        })
        .await?;

    Ok(sessions)
}
