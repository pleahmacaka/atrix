use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path};
use std::sync::Mutex;

use acp_room::attach;
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    Implementation, InitializeRequest, NewSessionRequest, SessionConfigOption,
};
use agent_client_protocol::{Agent, Client};
use anyhow::{Context as _, bail, ensure};
use atrix_client::assets::{Accepts, File, mime};
use atrix_client::{DENIED, FAILED, SessionEntry};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tokio_tungstenite::tungstenite::handshake::server::ErrorResponse;
use tokio_tungstenite::tungstenite::http::StatusCode;

use crate::{Caller, Host, Key, lock, reject};

const LIMIT: u64 = 8 << 20;

const SECRET_NAMES: [&str; 9] = [
    "token",
    "key",
    "credentials",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".git-credentials",
    "known_hosts",
    "authorized_keys",
];

const SECRET_WORDS: [&str; 5] = ["secret", "credential", "token", "password", "private"];

const SECRET_EXTENSIONS: [&str; 8] = ["pem", "key", "p12", "pfx", "jks", "keystore", "ppk", "gpg"];

const SECRET_FOLDERS: [&str; 5] = [".ssh", ".gnupg", ".aws", ".kube", ".docker"];

static ACCEPTS: Mutex<BTreeMap<String, Accepts>> = Mutex::new(BTreeMap::new());

static OPTIONS: Mutex<BTreeMap<String, Vec<SessionConfigOption>>> = Mutex::new(BTreeMap::new());

pub(crate) enum Request {
    Read(Key, String),
    Accepts(String),
    Options(String),
}

pub(crate) fn request(
    path: &str,
    params: &HashMap<String, String>,
) -> Result<Request, ErrorResponse> {
    let given = |name: &str| {
        params
            .get(name)
            .cloned()
            .ok_or_else(|| reject(StatusCode::BAD_REQUEST, &format!("{name} is required")))
    };

    match path {
        "asset" => Ok(Request::Read(
            (given("harness")?, given("id")?),
            given("path")?,
        )),
        "asset_accepts" => Ok(Request::Accepts(given("harness")?)),
        "asset_options" => Ok(Request::Options(given("harness")?)),
        _ => Err(reject(StatusCode::NOT_FOUND, "no such path")),
    }
}

impl Host {
    pub(crate) async fn asset(&self, request: Request, caller: Caller) -> anyhow::Result<String> {
        if !self.privileged(caller) {
            return Ok(DENIED.to_owned());
        }

        let answer = match request {
            Request::Read(key, path) => self.read_asset(&key, path).await,
            Request::Accepts(harness) => accepts(&harness).await,
            Request::Options(harness) => self.harness_options(&harness).await,
        };

        Ok(answer.unwrap_or_else(|error| format!("{FAILED}{error:#}")))
    }

    async fn harness_options(&self, harness: &str) -> anyhow::Result<String> {
        let offered = lock(&self.chosen).options(harness);
        if let Some(options) = offered {
            return Ok(serde_json::to_string(&options)?);
        }

        options(harness).await
    }

    async fn read_asset(&self, key: &Key, path: String) -> anyhow::Result<String> {
        let mut entry = self
            .entry(key)
            .await
            .context("This session is not on this device")?;
        crate::bot::claim(&self.dir, &mut entry);
        let home = self.dir.clone();
        let file = tokio::task::spawn_blocking(move || read(&home, &entry, &path)).await??;

        Ok(serde_json::to_string(&file)?)
    }
}

fn read(home: &Path, entry: &SessionEntry, wanted: &str) -> anyhow::Result<File> {
    ensure!(
        entry.remote.is_none(),
        "This file is in an SSH workspace, which Atrix cannot read from here"
    );
    let cwd = std::fs::canonicalize(&entry.cwd).context("The session's folder is gone")?;
    let path = std::fs::canonicalize(cwd.join(wanted)).context("The file is gone")?;
    let Ok(inside) = path.strip_prefix(&cwd) else {
        bail!("The file is outside the session's folder");
    };
    ensure!(
        !secret(inside),
        "The file may hold secrets, so Atrix does not share it"
    );
    if let Ok(home) = std::fs::canonicalize(home)
        && let Ok(within) = path.strip_prefix(&home)
    {
        let shared = within.starts_with("chat");
        ensure!(
            shared,
            "The file is part of Atrix's own data, so Atrix does not share it"
        );
    }

    let meta = std::fs::metadata(&path)?;
    ensure!(meta.is_file(), "The path is not a file");
    ensure!(
        meta.len() <= LIMIT,
        "The file is larger than {} MiB",
        LIMIT >> 20
    );
    let bytes = std::fs::read(&path)?;

    Ok(File {
        name: inside
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        path: path_text(&path),
        mime: mime(&path).map(str::to_owned),
        size: meta.len(),
        data: STANDARD.encode(bytes),
    })
}

fn path_text(path: &Path) -> String {
    let text = path.to_string_lossy();

    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

fn secret(inside: &Path) -> bool {
    let folder = inside.components().any(|part| match part {
        Component::Normal(name) => SECRET_FOLDERS
            .iter()
            .any(|folder| name.eq_ignore_ascii_case(folder)),
        _ => false,
    });
    let Some(name) = inside.file_name() else {
        return true;
    };
    let name = name.to_string_lossy().to_lowercase();
    let stem = name.split('.').next().unwrap_or_default();
    let extension = name.rsplit_once('.').map(|(_, extension)| extension);

    folder
        || name.starts_with(".env")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || name.starts_with("id_ecdsa")
        || name.starts_with("id_dsa")
        || SECRET_NAMES.contains(&name.as_str())
        || SECRET_NAMES.contains(&stem)
        || SECRET_WORDS.iter().any(|word| name.contains(word))
        || extension.is_some_and(|extension| SECRET_EXTENSIONS.contains(&extension))
}

async fn accepts(harness: &str) -> anyhow::Result<String> {
    let known = lock(&ACCEPTS).get(harness).copied();
    let accepted = match known {
        Some(accepted) => accepted,
        None => {
            let probed = probe(harness).await?;
            lock(&ACCEPTS).insert(harness.to_owned(), probed);
            probed
        }
    };

    Ok(serde_json::to_string(&accepted)?)
}

async fn probe(harness: &str) -> anyhow::Result<Accepts> {
    let transport = attach::spawnable(&crate::agents::find(harness).await?)?;
    let accepted = Client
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
            let prompt = init.agent_capabilities.prompt_capabilities;

            Ok(Accepts {
                image: prompt.image,
                audio: prompt.audio,
                embedded: prompt.embedded_context,
            })
        })
        .await?;

    Ok(accepted)
}

async fn options(harness: &str) -> anyhow::Result<String> {
    let known = lock(&OPTIONS).get(harness).cloned();
    let options = match known {
        Some(options) => options,
        None => {
            let probed = probe_options(harness).await?;
            lock(&OPTIONS).insert(harness.to_owned(), probed.clone());
            probed
        }
    };

    Ok(serde_json::to_string(&options)?)
}

async fn probe_options(harness: &str) -> anyhow::Result<Vec<SessionConfigOption>> {
    let cwd = std::env::temp_dir().join("atrix-options");
    std::fs::create_dir_all(&cwd)?;
    let transport = attach::spawnable(&crate::agents::find(harness).await?)?;
    let options = Client
        .v1()
        .name("atrix")
        .connect_with(transport, async move |cx: ConnectionTo<Agent>| {
            cx.send_request(
                InitializeRequest::new(ProtocolVersion::V1)
                    .client_info(Implementation::new("atrix", env!("CARGO_PKG_VERSION"))),
            )
            .block_task()
            .await?;
            let session = cx
                .send_request(NewSessionRequest::new(cwd))
                .block_task()
                .await?;

            Ok(session.config_options.unwrap_or_default())
        })
        .await?;

    Ok(options)
}
