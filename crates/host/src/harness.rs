use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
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

const LIST_TIMEOUT: Duration = Duration::from_secs(30);

const FRESH: Duration = Duration::from_secs(60);

const KEPT: Duration = Duration::from_secs(10 * 60);

const BLIND: Duration = Duration::from_secs(5 * 60);

const SETTLE: Duration = Duration::from_secs(3);

const DEPTH: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Print {
    count: u64,
    newest: Option<SystemTime>,
}

struct Listed {
    print: Option<Print>,
    at: Instant,
    sessions: Vec<SessionEntry>,
}

impl Listed {
    fn reusable(&self, print: Option<Print>) -> bool {
        let age = self.at.elapsed();

        match (print, self.print) {
            (Some(now), Some(then)) if now == then => age < KEPT,
            (None, _) => age < BLIND,
            _ => age < FRESH,
        }
    }
}

static LISTED: Mutex<BTreeMap<String, Listed>> = Mutex::new(BTreeMap::new());

pub(crate) fn forget(harness: &str) {
    crate::lock(&LISTED).remove(harness);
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
        if depth > 0 && meta.is_dir() {
            walk(&entry.path(), depth - 1, print);
        }
    }
}

pub(crate) async fn list_all() -> Vec<SessionEntry> {
    let (launchable, prints) = tokio::task::spawn_blocking(|| {
        let launchable = crate::agents::launchable();
        let prints: Vec<_> = launchable
            .iter()
            .map(|(_, detected)| {
                let dir = detected.install.state_dir().map(watched)?;

                Some((fingerprint(&dir), dir))
            })
            .collect();

        (launchable, prints)
    })
    .await
    .unwrap_or_default();

    let mut kept = Vec::new();
    let mut lists = Vec::new();

    for (ix, (id, detected)) in launchable.into_iter().enumerate() {
        let (print, dir) = prints.get(ix).cloned().flatten().unzip();
        if let Some(listed) = crate::lock(&LISTED)
            .get(&id)
            .filter(|listed| listed.reusable(print))
        {
            kept.extend(listed.sessions.iter().cloned());
            continue;
        }
        let transport = match attach::spawnable(&detected) {
            Ok(transport) => transport,
            Err(error) => {
                log::warn!("cannot start {id} to list its sessions: {error:#}");
                continue;
            }
        };
        lists.push(async move {
            let sessions: Vec<SessionEntry> =
                match tokio::time::timeout(LIST_TIMEOUT, list(transport)).await {
                    Ok(Ok((sessions, embeds))) => sessions
                        .into_iter()
                        .map(|info| entry(&id, info, embeds))
                        .collect(),
                    Ok(Err(error)) => {
                        log::warn!("cannot list {id} sessions: {error:#}");
                        return previous(&id);
                    }
                    Err(_) => {
                        log::warn!("{id} did not list its sessions in time");
                        return previous(&id);
                    }
                };
            let at = Instant::now();
            let listed = Listed {
                print: None,
                at,
                sessions: sessions.clone(),
            };
            crate::lock(&LISTED).insert(id.clone(), listed);
            if let Some(dir) = dir {
                tokio::spawn(settle(id, at, dir));
            }

            sessions
        });
    }

    futures_util::future::join_all(lists)
        .await
        .into_iter()
        .flatten()
        .chain(kept)
        .collect()
}

async fn settle(harness: String, at: Instant, dir: PathBuf) {
    tokio::time::sleep(SETTLE).await;
    let Ok(print) = tokio::task::spawn_blocking(move || fingerprint(&dir)).await else {
        return;
    };
    if let Some(listed) = crate::lock(&LISTED).get_mut(&harness)
        && listed.at == at
    {
        listed.print = Some(print);
    }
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
    let transport = attach::spawnable(&crate::profiles::detect(harness)?)?;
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
    forget(harness);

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
