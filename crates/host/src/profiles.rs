use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use acp_room::attach;
use anyhow::Context as _;
use atrix_client::{DENIED, FAILED, Profile, Profiles};
use tokio_tungstenite::tungstenite::handshake::server::ErrorResponse;
use tokio_tungstenite::tungstenite::http::StatusCode;

use crate::{Caller, Host, agents, reject};

static STORE: OnceLock<tackroom::Profiles> = OnceLock::new();

pub(crate) enum Request {
    List {
        fresh: bool,
    },
    Create {
        harness: String,
        name: String,
        path: Option<PathBuf>,
    },
    Install(String),
    Remove(String),
}

pub(crate) fn init(dir: &Path) {
    let root = dir.join("harnesses");
    let _ = STORE.set(tackroom::Profiles::new(
        std::path::absolute(&root).unwrap_or(root),
    ));
}

fn store() -> anyhow::Result<&'static tackroom::Profiles> {
    STORE.get().context("Profiles are not ready yet. Try again")
}

pub(crate) fn detect(id: &str) -> anyhow::Result<tackroom::Detected> {
    let (_, Some(name)) = tackroom::split(id) else {
        return attach::find(id);
    };

    store()?
        .find(id)?
        .detect()
        .filter(|detected| detected.acp_command().is_some())
        .with_context(|| format!("{name} is not installed. Install it in Settings first."))
}

pub(crate) fn installed() -> Vec<(String, tackroom::Detected)> {
    let profiles = store().map(tackroom::Profiles::list).unwrap_or_default();

    agents::parallel(&profiles, |profile| Some((profile.id(), profile.detect()?)))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|(id, detected)| {
            let ready = detected.acp_command().is_some();
            if !ready {
                agents::warn_stranded(id, detected);
            }

            ready
        })
        .collect()
}

pub(crate) fn request(
    path: &str,
    params: &HashMap<String, String>,
) -> Result<Request, ErrorResponse> {
    let given = |name: &str| {
        params
            .get(name)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| reject(StatusCode::BAD_REQUEST, &format!("{name} is required")))
    };

    match path {
        "profiles" => Ok(Request::List {
            fresh: params.contains_key("fresh"),
        }),
        "profile_create" => Ok(Request::Create {
            harness: given("harness")?,
            name: given("name")?,
            path: given("path").ok().map(PathBuf::from),
        }),
        "profile_install" => Ok(Request::Install(given("name")?)),
        "profile_remove" => Ok(Request::Remove(given("name")?)),
        _ => Err(reject(StatusCode::NOT_FOUND, "no such path")),
    }
}

impl Host {
    pub(crate) fn configurable(&self, caller: Caller, harness: &str) -> bool {
        match tackroom::split(harness).1 {
            Some(_) => self.privileged(caller),
            None => matches!(caller, Caller::Local),
        }
    }

    pub(crate) async fn profile(&self, request: Request, caller: Caller) -> anyhow::Result<String> {
        if !matches!(request, Request::List { .. }) && !self.privileged(caller) {
            return Ok(DENIED.to_owned());
        }
        let _installing = match request {
            Request::Install(_) | Request::Remove(_) => Some(self.installing.lock().await),
            Request::List { .. } | Request::Create { .. } => None,
        };
        let done = tokio::task::spawn_blocking(move || answer(request)).await?;

        Ok(done.unwrap_or_else(|error| format!("{FAILED}{error:#}")))
    }
}

fn answer(request: Request) -> anyhow::Result<String> {
    let store = store()?;

    let changes = !matches!(request, Request::List { .. });
    let answer = match request {
        Request::List { fresh } => serde_json::to_string(&list(store, fresh))?,
        Request::Create {
            harness,
            name,
            path,
        } => {
            let found = tackroom::harness(&harness)
                .with_context(|| format!("{harness} is unknown. Update Atrix."))?;
            serde_json::to_string(&entry(&store.create(found, &name, path)?, None))?
        }
        Request::Install(name) => {
            let profile = store.get(&name)?;
            let detected = profile.install(None)?;
            let agent = agents::describe(&detected, &profile.id());
            serde_json::to_string(&entry(&profile, Some(agent)))?
        }
        Request::Remove(name) => {
            store.remove(&name)?;
            "ok".to_owned()
        }
    };
    if changes {
        agents::rescan();
    }

    Ok(answer)
}

fn list(store: &tackroom::Profiles, fresh: bool) -> Profiles {
    let profiles = store.list();
    let agents = agents::parallel(&profiles, |profile| {
        let detected = if fresh {
            profile.refresh()?
        } else {
            profile.detect()?
        };

        Some(agents::describe(&detected, &profile.id()))
    });

    Profiles {
        profiles: profiles
            .iter()
            .zip(agents)
            .map(|(profile, agent)| entry(profile, agent.flatten()))
            .collect(),
        isolated: tackroom::HARNESSES
            .iter()
            .filter(|harness| harness.portable() && !matches!(harness.acp, tackroom::Acp::None))
            .map(|harness| harness.id.to_owned())
            .collect(),
    }
}

fn entry(profile: &tackroom::Profile, agent: Option<atrix_client::Agent>) -> Profile {
    Profile {
        agent,
        id: profile.id(),
        name: profile.name.clone(),
        harness: profile.harness.id.to_owned(),
        path: profile.prefix.to_string_lossy().into_owned(),
        custom: profile.custom,
    }
}

pub(crate) fn homes(harness: &str, home: &Path, default: &str) -> Vec<PathBuf> {
    let own = store()
        .map(tackroom::Profiles::list)
        .unwrap_or_default()
        .into_iter()
        .filter(|profile| profile.harness.id == harness)
        .map(|profile| profile.prefix.join("home"));

    std::iter::once(home.join(default)).chain(own).collect()
}
