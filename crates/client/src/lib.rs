pub mod assets;
pub mod bot;
pub mod disk;
pub mod extensions;
pub mod history;
mod profiles;
pub mod remote;
pub mod replica;
pub mod session;
pub mod speech;
pub mod subagent;
mod tunnel;
pub mod vaults;
pub mod wire;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};

use acp_room::event::{Down, Event, Participant};
use acp_room::link::{self, RoomSender};
use anyhow::Context;
use futures_util::{SinkExt, StreamExt};
use iroh::EndpointId;
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{self, Message, http::StatusCode};

pub use acp_room;

pub const PORT: u16 = 7979;

pub const ALPN: &[u8] = b"atrix/0";

const SCHEME: &str = "atrix://";

const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

const LOOPBACK: std::time::Duration = std::time::Duration::from_millis(100);

const ANSWER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45);

const CHUNK: usize = 1 << 20;

pub const TRUST_AFTER: u64 = 12 * 60 * 60;

pub const DENIED: &str = "denied";

pub const SAME: &str = "same";

pub const EXPIRED: &str = "This QR code or link has expired. Show a new one on the other device.";

pub const UNPAIRED: &str =
    "These devices are no longer paired. Pair them again with a new QR code.";

const GUEST: &str = "guest";

const NAME_LIMIT: usize = 64;

pub const MIRROR_KEY: &str = "atrix/mirror";

pub const INVITE_LIFETIME: std::time::Duration = std::time::Duration::from_secs(5 * 60);

static VIA: OnceLock<(u16, String)> = OnceLock::new();

type Heard = HashMap<(EndpointId, String), Arc<str>>;

const HEARD_LIMIT: usize = 64;

static HEARD: LazyLock<Mutex<Heard>> = LazyLock::new(Mutex::default);

fn heard() -> MutexGuard<'static, Heard> {
    HEARD.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn route_through(port: u16, token: String) {
    if VIA.set((port, token)).is_err() {
        log::warn!("tunnels already go through a local host");
    }
}

pub async fn tunnel(id: EndpointId) -> anyhow::Result<SocketAddr> {
    tunnel::open(id).await
}

pub async fn local(port: u16, token: &str) -> anyhow::Result<(Remote, String)> {
    #[derive(Deserialize)]
    struct Me {
        link: String,
        version: String,
    }

    // Windows keeps trying a closed loopback port for 2 s before it reports the refusal
    let stream = tokio::time::timeout(LOOPBACK, TcpStream::connect(("127.0.0.1", port)))
        .await
        .context("no host is running")??;
    let url = format!("ws://127.0.0.1:{port}/me?token={}", encode(token));
    let connect = tokio_tungstenite::client_async(url, stream);
    let (socket, _) = tokio::time::timeout(CONNECT_TIMEOUT, connect)
        .await
        .context("the host did not answer in time")??;
    let me: Me = serde_json::from_str(&answer(socket).await?)?;
    let mut remote = Remote::parse(&me.link).context("the host sent a broken link")?;
    remote.local = Some(port);

    Ok((remote, me.version))
}

async fn fetch(url: String) -> anyhow::Result<String> {
    post(url, None).await
}

async fn post(url: String, body: Option<String>) -> anyhow::Result<String> {
    let connect = tokio_tungstenite::connect_async(url);
    let (mut socket, _) = tokio::time::timeout(CONNECT_TIMEOUT, connect)
        .await
        .context("the device did not answer in time")??;
    if let Some(body) = body {
        socket.send(Message::text(body)).await?;
    }

    answer(socket).await
}

async fn answer<S: AsyncRead + AsyncWrite + Unpin>(
    mut socket: WebSocketStream<S>,
) -> anyhow::Result<String> {
    while let Some(message) = socket.next().await {
        if let Message::Text(text) = message? {
            return Ok(text.to_string());
        }
    }

    anyhow::bail!("the device closed without an answer")
}

pub(crate) async fn soon<T>(work: impl Future<Output = anyhow::Result<T>>) -> anyhow::Result<T> {
    tokio::time::timeout(ANSWER_TIMEOUT, work)
        .await
        .context("the device did not answer in time")?
}

#[must_use]
pub fn unpaired(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<tungstenite::Error>(),
        Some(tungstenite::Error::Http(response)) if response.status() == StatusCode::FORBIDDEN
    )
}

fn missing(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<tungstenite::Error>(),
        Some(tungstenite::Error::Http(response)) if response.status() == StatusCode::NOT_FOUND
    )
}

fn refusal(error: anyhow::Error) -> anyhow::Error {
    let reason = match error.downcast_ref::<tungstenite::Error>() {
        Some(tungstenite::Error::Http(response)) => response
            .body()
            .as_deref()
            .map(|body| String::from_utf8_lossy(body).trim().to_owned())
            .filter(|reason| !reason.is_empty()),
        _ => None,
    };

    reason.map_or(error, anyhow::Error::msg)
}

fn fields(link: &str) -> Option<(EndpointId, impl Fn(&str) -> Option<String>)> {
    let (id, query) = link.trim().strip_prefix(SCHEME)?.split_once('?')?;
    let id = id.trim_end_matches('/').parse().ok()?;
    let query = query.to_owned();
    let param = move |name: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(key, _)| *key == name)
            .map(|(_, value)| percent_decode_str(value).decode_utf8_lossy().into_owned())
    };

    Some((id, param))
}

#[must_use]
pub fn invite_code(link: &str) -> Option<(EndpointId, String)> {
    let (id, param) = fields(link)?;

    param("code")
        .filter(|code| !code.is_empty())
        .map(|code| (id, code))
}

pub use profiles::{Profile, Profiles, split};
pub use tunnel::{identify, identity, leave, redial, stale, transport, use_endpoint};

#[must_use]
pub fn timestamp() -> String {
    jiff::Timestamp::now().to_string()
}

#[must_use]
pub fn timestamp_of(time: std::time::SystemTime) -> Option<String> {
    let at = jiff::Timestamp::try_from(time).ok()?;

    Some(format!("{at:.3}"))
}

#[must_use]
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub link: String,
    pub name: String,
    #[serde(default)]
    pub named: u64,
    pub added: u64,
    #[serde(default)]
    pub trusted: bool,
    #[serde(default)]
    pub removed: Option<u64>,
}

impl Member {
    // a guest such as a phone runs no host, so nothing can dial it
    #[must_use]
    pub fn remote(&self) -> Option<Remote> {
        Remote::parse(&self.link)
            .filter(|remote| remote.token != GUEST)
            .map(|remote| Remote {
                name: self.name.clone(),
                ..remote
            })
    }

    #[must_use]
    pub fn guest(&self) -> bool {
        self.remote().is_none()
    }

    #[must_use]
    pub fn id(&self) -> Option<EndpointId> {
        Remote::parse(&self.link).map(|remote| remote.id)
    }

    #[must_use]
    pub fn present(&self) -> bool {
        self.removed.is_none_or(|removed| self.added > removed)
    }

    #[must_use]
    pub fn is_trusted(&self, now: u64) -> bool {
        self.trusted || now >= self.trusted_at()
    }

    #[must_use]
    pub fn trusted_at(&self) -> u64 {
        self.added.saturating_add(TRUST_AFTER)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hit {
    pub harness: String,
    pub id: String,
    pub snippet: String,
}

#[must_use]
pub fn find_all(text: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    let needle: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return Vec::new();
    }

    let hay: Vec<(usize, char)> = text
        .char_indices()
        .map(|(at, c)| (at, c.to_lowercase().next().unwrap_or(c)))
        .collect();
    let mut found = Vec::new();
    let mut start = 0;

    while start + needle.len() <= hay.len() {
        let window = &hay[start..start + needle.len()];
        if window.iter().map(|(_, c)| *c).eq(needle.iter().copied()) {
            let end = hay
                .get(start + needle.len())
                .map_or(text.len(), |(at, _)| *at);
            found.push(hay[start].0..end);
            start += needle.len();
        } else {
            start += 1;
        }
    }

    found
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Agent {
    pub harness: String,
    pub version: Option<String>,
    pub email: Option<String>,
    pub plan: Option<String>,
    pub limits: Vec<Limit>,
    #[serde(default)]
    pub update: Option<String>,
    #[serde(default)]
    pub stale: bool,
    #[serde(default)]
    pub spend: Option<Spend>,
    #[serde(default)]
    pub skills: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Limit {
    pub label: String,
    pub used: f32,
    pub resets_at: Option<i64>,
    #[serde(default)]
    pub minutes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spend {
    pub usd: f64,
    pub tokens: u64,
    pub since: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigFormat {
    Json,
    Jsonc,
    Toml,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigFile {
    pub path: String,
    pub format: ConfigFormat,
    pub content: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigSave {
    pub base: Option<String>,
    pub content: String,
}

pub const FAILED: &str = "error: ";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionEntry {
    pub harness: String,
    pub id: String,
    pub cwd: PathBuf,
    pub title: Option<String>,
    pub updated_at: Option<String>,
    #[serde(default)]
    pub open: bool,
    #[serde(default)]
    pub live: bool,
    #[serde(default)]
    pub embeds: bool,
    #[serde(default)]
    pub remote: Option<Box<remote::Workspace>>,
}

impl SessionEntry {
    #[must_use]
    pub fn label(&self) -> String {
        self.title
            .clone()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "Untitled session".to_owned())
    }

    #[must_use]
    pub fn folder(&self) -> String {
        if let Some(workspace) = &self.remote {
            return workspace.name();
        }
        let path = self.cwd.to_string_lossy();

        path.rsplit(['/', '\\'])
            .find(|part| !part.is_empty())
            .unwrap_or(&path)
            .to_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub id: EndpointId,
    pub name: String,
    pub token: String,
    pub local: Option<u16>,
}

impl Remote {
    #[must_use]
    pub fn parse(link: &str) -> Option<Self> {
        let (id, param) = fields(link)?;
        let token = param("token").filter(|token| !token.is_empty())?;
        let name = param("name").unwrap_or_else(|| "Device".to_owned());

        Some(Self {
            id,
            name,
            token,
            local: None,
        })
    }

    #[must_use]
    pub fn guest(id: EndpointId, name: &str) -> Self {
        let name: String = name.trim().chars().take(NAME_LIMIT).collect();

        Self {
            id,
            name,
            token: GUEST.to_owned(),
            local: None,
        }
    }

    pub async fn resolve(link: &str) -> anyhow::Result<Self> {
        let (id, code) = invite_code(link).context("not a device link")?;
        let inviter = Self {
            id,
            name: String::new(),
            token: String::new(),
            local: None,
        };
        let mut params = vec![("code", code.as_str())];
        params.extend(identity().map(|(_, name)| ("guest", name)));
        let answer = inviter.poll("redeem", &params).await?;
        anyhow::ensure!(answer != DENIED, "{EXPIRED}");

        Self::parse(&answer).context("the device sent an invalid link")
    }

    #[must_use]
    pub fn invite_link(&self, code: &str) -> String {
        format!(
            "{SCHEME}{}?code={}&name={}",
            self.id,
            encode(code),
            encode(&self.name)
        )
    }

    pub async fn invite(&self) -> anyhow::Result<String> {
        let answer = self.ask("invite", &[]).await?;
        anyhow::ensure!(answer != DENIED, "{} refused the request", self.name);

        Ok(answer)
    }

    pub async fn redeemed(&self, link: &str) -> anyhow::Result<bool> {
        Ok(self.ask("redeemed", &[("link", link)]).await? == "yes")
    }

    pub async fn revoke(&self, link: &str) -> anyhow::Result<()> {
        self.command("revoke", &[("link", link)]).await
    }

    #[must_use]
    pub fn link(&self) -> String {
        format!(
            "{SCHEME}{}?token={}&name={}",
            self.id,
            encode(&self.token),
            encode(&self.name)
        )
    }

    async fn url(&self, path: &str, params: &[(&str, &str)]) -> anyhow::Result<String> {
        let base = match (self.local, VIA.get()) {
            (Some(port), _) => format!("ws://127.0.0.1:{port}"),
            (None, Some((port, token))) => {
                let addr = fetch(format!(
                    "ws://127.0.0.1:{port}/tunnel?token={}&device={}",
                    encode(token),
                    self.id
                ))
                .await?;
                format!("ws://{addr}")
            }
            (None, None) => format!("ws://{}", tunnel::open(self.id).await?),
        };
        let mut url = format!("{base}/{path}?token={}", encode(&self.token));

        for (name, value) in params {
            url.push_str(&format!("&{name}={}", encode(value)));
        }

        Ok(url)
    }

    async fn ask(&self, path: &str, params: &[(&str, &str)]) -> anyhow::Result<String> {
        fetch(self.url(path, params).await?).await
    }

    pub(crate) async fn poll(&self, path: &str, params: &[(&str, &str)]) -> anyhow::Result<String> {
        soon(self.ask(path, params)).await
    }

    pub(crate) async fn recall(
        &self,
        path: &str,
        params: &[(&str, &str)],
    ) -> anyhow::Result<String> {
        if self.local.is_some() {
            return self.poll(path, params).await;
        }
        let slot = (self.id, format!("{path}{params:?}"));
        let known = heard().get(&slot).cloned();
        let digest = known.as_deref().map(replica::hash);
        let asked: Vec<_> = params
            .iter()
            .copied()
            .chain(digest.as_deref().map(|digest| ("known", digest)))
            .collect();

        let answer = self.poll(path, &asked).await?;
        if answer == SAME
            && let Some(known) = known
        {
            return Ok(known.to_string());
        }
        let mut heard = heard();
        if heard.len() >= HEARD_LIMIT {
            heard.clear();
        }
        heard.insert(slot, answer.as_str().into());

        Ok(answer)
    }

    pub async fn search(&self, query: &str) -> anyhow::Result<Vec<Hit>> {
        Ok(serde_json::from_str(
            &self.poll("search", &[("q", query)]).await?,
        )?)
    }

    pub async fn quit(&self) -> anyhow::Result<()> {
        self.command("quit", &[]).await
    }

    pub async fn sessions(&self) -> anyhow::Result<Vec<SessionEntry>> {
        Ok(serde_json::from_str(&self.recall("sessions", &[]).await?)?)
    }

    pub async fn attached(&self) -> anyhow::Result<Vec<(String, String)>> {
        match self.poll("attached", &[]).await {
            Ok(answer) => Ok(serde_json::from_str(&answer)?),
            Err(error) if missing(&error) => Ok(self
                .sessions()
                .await?
                .into_iter()
                .filter(|entry| entry.open)
                .map(|entry| (entry.harness, entry.id))
                .collect()),
            Err(error) => Err(error),
        }
    }

    pub async fn room(&self, room: &str) -> anyhow::Result<Option<(String, String)>> {
        Ok(serde_json::from_str(
            &self.ask("room", &[("room", room)]).await?,
        )?)
    }

    pub async fn devices(&self) -> anyhow::Result<Vec<Member>> {
        Ok(serde_json::from_str(&self.poll("devices", &[]).await?)?)
    }

    pub async fn pair(&self, invite: &str) -> anyhow::Result<()> {
        self.command("pair", &[("link", invite)]).await
    }

    pub async fn join(&self, roster: &[Member]) -> anyhow::Result<Vec<Member>> {
        self.exchange("join", roster).await
    }

    pub async fn sync(&self, roster: &[Member]) -> anyhow::Result<Vec<Member>> {
        self.exchange("sync", roster).await
    }

    pub async fn trust(&self, id: &str) -> anyhow::Result<()> {
        self.command("trust", &[("device", id)]).await
    }

    pub async fn unpair(&self, id: &str) -> anyhow::Result<()> {
        self.command("unpair", &[("device", id)]).await
    }

    pub async fn rename(&self, id: &str, name: &str) -> anyhow::Result<()> {
        self.command("rename", &[("device", id), ("name", name)])
            .await
    }

    async fn exchange(&self, path: &str, roster: &[Member]) -> anyhow::Result<Vec<Member>> {
        let roster = serde_json::to_string(roster)?;
        let answer = self.poll(path, &[("roster", &roster)]).await?;
        anyhow::ensure!(answer != DENIED, "{} refused the request", self.name);

        Ok(serde_json::from_str(&answer)?)
    }

    async fn command(&self, path: &str, params: &[(&str, &str)]) -> anyhow::Result<()> {
        let answer = self.ask(path, params).await?;
        self.answered(&answer)?;

        Ok(())
    }

    pub async fn version(&self) -> anyhow::Result<Option<String>> {
        match self.poll("version", &[]).await {
            Ok(version) => Ok(Some(version)),
            Err(error) if missing(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub async fn harnesses(&self) -> anyhow::Result<Vec<String>> {
        Ok(serde_json::from_str(&self.poll("harnesses", &[]).await?)?)
    }

    pub async fn agents(&self) -> anyhow::Result<Vec<Agent>> {
        Ok(serde_json::from_str(&self.poll("agents", &[]).await?)?)
    }

    pub async fn upgrade(&self, harness: &str) -> anyhow::Result<()> {
        self.command("upgrade", &[("harness", harness)]).await
    }

    pub async fn restart(&self, harness: &str) -> anyhow::Result<()> {
        self.command("restart", &[("harness", harness)]).await
    }

    pub async fn configs(&self, harness: &str) -> anyhow::Result<Vec<ConfigFile>> {
        let answer = self.ask("config", &[("harness", harness)]).await?;

        Ok(serde_json::from_str(self.answered(&answer)?)?)
    }

    pub async fn save_config(
        &self,
        harness: &str,
        path: &str,
        base: Option<&str>,
        content: &str,
    ) -> anyhow::Result<()> {
        let url = self
            .url("config_save", &[("harness", harness), ("path", path)])
            .await?;
        let body = serde_json::to_string(&ConfigSave {
            base: base.map(str::to_owned),
            content: content.to_owned(),
        })?;
        let answer = post(url, Some(body)).await?;
        self.answered(&answer)?;

        Ok(())
    }

    pub async fn subagent(
        &self,
        entry: &SessionEntry,
        agent: &str,
        hint: &str,
        brief: bool,
    ) -> anyhow::Result<Option<subagent::Thread>> {
        let mut params = vec![
            ("harness", entry.harness.as_str()),
            ("id", &entry.id),
            ("agent", agent),
            ("hint", hint),
        ];
        if brief {
            params.push(("brief", "1"));
        }
        match self.recall("subagent", &params).await {
            Ok(answer) => Ok(serde_json::from_str(&answer)?),
            Err(error) if missing(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub async fn speech(&self) -> anyhow::Result<speech::Load> {
        Ok(serde_json::from_str(&self.poll("speech", &[]).await?)?)
    }

    pub async fn transcribe(
        &self,
        audio: &[u8],
        rate: Option<u32>,
        language: Option<&str>,
    ) -> anyhow::Result<speech::Heard> {
        let (sender, chunks) = tokio::sync::mpsc::unbounded_channel();
        for chunk in audio.chunks(CHUNK) {
            sender.send(chunk.to_vec())?;
        }
        drop(sender);

        self.hear(rate, language, false, chunks, |_| {}).await
    }

    pub async fn hear(
        &self,
        rate: Option<u32>,
        language: Option<&str>,
        live: bool,
        mut audio: UnboundedReceiver<Vec<u8>>,
        mut partial: impl FnMut(String),
    ) -> anyhow::Result<speech::Heard> {
        let rate = rate.map(|rate| rate.to_string());
        let mut params = Vec::new();
        params.extend(live.then_some(("live", "1")));
        params.extend(rate.as_deref().map(|rate| ("rate", rate)));
        params.extend(language.map(|language| ("language", language)));
        let connect = tokio_tungstenite::connect_async(self.url("transcribe", &params).await?);
        let (mut socket, _) = tokio::time::timeout(CONNECT_TIMEOUT, connect)
            .await
            .context("the device did not answer in time")??;
        let mut sending = true;

        loop {
            tokio::select! {
                chunk = audio.recv(), if sending => match chunk {
                    Some(chunk) => socket.send(Message::binary(chunk)).await?,
                    None => {
                        socket.send(Message::text(speech::END)).await?;
                        sending = false;
                    }
                },
                message = socket.next() => match message.transpose()? {
                    Some(Message::Text(text)) => match serde_json::from_str(self.answered(&text)?)? {
                        speech::Said::Partial(text) => partial(text),
                        speech::Said::Done(heard) => return Ok(heard),
                    },
                    Some(_) => {}
                    None => anyhow::bail!("{} closed without an answer", self.name),
                },
            }
        }
    }

    fn answered<'a>(&self, answer: &'a str) -> anyhow::Result<&'a str> {
        anyhow::ensure!(answer != DENIED, "{} refused the request", self.name);
        if let Some(error) = answer.strip_prefix(FAILED) {
            anyhow::bail!("{error}");
        }

        Ok(answer)
    }

    pub async fn create(
        &self,
        harness: &str,
        cwd: &str,
        config: &[(String, String)],
        mcp: bool,
        remote: Option<&str>,
    ) -> anyhow::Result<SessionEntry> {
        let config = serde_json::to_string(config)?;
        let mut params = vec![("harness", harness), ("cwd", cwd), ("config", &config)];
        if mcp {
            params.push(("mcp", "1"));
        }
        if let Some(remote) = remote {
            params.push(("remote", remote));
        }
        let answer = self.ask("new", &params).await?;

        Ok(serde_json::from_str(self.answered(&answer)?)?)
    }

    pub async fn stamp(&self, entry: &SessionEntry) -> anyhow::Result<String> {
        self.poll("stamp", &[("harness", &entry.harness), ("id", &entry.id)])
            .await
    }

    pub async fn wake(&self, entry: &SessionEntry) -> anyhow::Result<()> {
        self.command("wake", &[("harness", &entry.harness), ("id", &entry.id)])
            .await
    }

    pub async fn close(&self, entry: &SessionEntry) -> anyhow::Result<()> {
        self.ask("close", &[("harness", &entry.harness), ("id", &entry.id)])
            .await?;

        Ok(())
    }

    pub async fn cancel(&self, entry: &SessionEntry) -> anyhow::Result<()> {
        self.command("cancel", &[("harness", &entry.harness), ("id", &entry.id)])
            .await
    }

    pub async fn retitle(&self, entry: &SessionEntry, title: &str) -> anyhow::Result<()> {
        self.command(
            "retitle",
            &[
                ("harness", &entry.harness),
                ("id", &entry.id),
                ("title", title),
            ],
        )
        .await
    }

    pub async fn watch(
        &self,
        entry: &SessionEntry,
        mcp: Option<bool>,
    ) -> anyhow::Result<(RoomSender, UnboundedReceiver<Down>)> {
        self.tune(entry, mcp, Some(0)).await
    }

    async fn tune(
        &self,
        entry: &SessionEntry,
        mcp: Option<bool>,
        since: Option<u64>,
    ) -> anyhow::Result<(RoomSender, UnboundedReceiver<Down>)> {
        let mut params = vec![
            ("harness", entry.harness.as_str()),
            ("id", &entry.id),
            ("lazy", "1"),
        ];
        if let Some(mcp) = mcp {
            params.push(("mcp", if mcp { "1" } else { "0" }));
        }
        let url = self.url("session", &params).await?;

        link::open(&url, since)
            .await
            .map_err(refusal)
            .context("cannot reach the session")
    }

    pub async fn open(
        &self,
        entry: &SessionEntry,
        me: &str,
        mcp: Option<bool>,
    ) -> anyhow::Result<(RoomSender, UnboundedReceiver<Down>)> {
        let (room, down) = self.watch(entry, mcp).await?;
        room.send(Event::Join {
            who: Participant::Human(me.to_owned()),
        });

        Ok((room, down))
    }
}

fn encode(value: &str) -> String {
    utf8_percent_encode(value, NON_ALPHANUMERIC).to_string()
}
