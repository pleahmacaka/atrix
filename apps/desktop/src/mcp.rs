mod assets;
mod notes;
mod profiles;
pub mod remote;
mod room;
mod speech;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::v1::schema::{
    SessionConfigId, SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory,
    SessionConfigOptionValue, SessionConfigSelectOption, SessionConfigSelectOptions,
};
use atrix_client::history::{self, Log, SessionUri};
use atrix_client::{Member, Remote, SessionEntry};
use atrix_ui::Settings;
use atrix_ui::notes::Actor;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::schemars::{self, JsonSchema};
use rmcp::{ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use serde::Deserialize;
use tokio::task::JoinSet;

const PING: Duration = Duration::from_secs(5);

const LISTING: Duration = Duration::from_secs(15);

const READ_LIMIT: usize = 8000;

const READ_MAX: usize = 50_000;

const PAGE: usize = 20;

const PAGE_MAX: usize = 100;

const REPLY_WAIT: u64 = 120;

const REPLY_MAX: u64 = 600;

pub async fn serve(port: u16, token: String, dir: PathBuf) -> anyhow::Result<()> {
    atrix_client::route_through(port, token.clone());
    let (host, _) = atrix_client::local(port, &token).await.map_err(|error| {
        anyhow::anyhow!("The Atrix host is not running ({error:#}); start Atrix and retry.")
    })?;
    let settings = Settings::load(Some(&dir));
    let mut tools = Atrix::tool_router()
        + Atrix::speech_router()
        + Atrix::profile_router()
        + Atrix::asset_router();
    if settings.knowledge {
        tools += Atrix::note_router();
    }

    let atrix = Atrix {
        host,
        notes: atrix_ui::notes::root(&dir),
        home: dir.clone(),
        mcp: settings.atrix_mcp,
        remembered: settings.options,
        scanned: Arc::default(),
        tools,
    };

    atrix
        .serve(rmcp::transport::stdio())
        .await?
        .waiting()
        .await?;

    Ok(())
}

#[derive(Clone)]
struct Atrix {
    host: Remote,
    notes: PathBuf,
    home: PathBuf,
    mcp: bool,
    remembered: std::collections::BTreeMap<String, Vec<SessionConfigOption>>,
    scanned: Arc<Mutex<assets::Scanned>>,
    tools: ToolRouter<Self>,
}

const DEVICE: &str = "Device id or name from list_devices. Defaults to this device.";

#[derive(Deserialize, JsonSchema)]
struct DeviceArgs {
    #[schemars(description = DEVICE)]
    device: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct SessionArgs {
    #[schemars(
        description = "Session uri, like atrix://session/<device id>/<harness>/<session id> from a mention. Use it instead of device, harness and id."
    )]
    uri: Option<String>,
    #[schemars(description = DEVICE)]
    device: Option<String>,
    #[schemars(description = "Harness id of the session, like claude-code or codex.")]
    harness: Option<String>,
    #[schemars(description = "Session id.")]
    id: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct FindArgs {
    #[schemars(description = "Case-insensitive part of the title.")]
    title: Option<String>,
    #[schemars(description = "Device id or name. Omit to search every paired device.")]
    device: Option<String>,
    #[schemars(description = "Harness id, like claude-code or codex.")]
    harness: Option<String>,
    #[schemars(description = "Case-insensitive part of the working folder path.")]
    folder: Option<String>,
    #[schemars(description = "true for sessions Atrix has open, false for the rest.")]
    open: Option<bool>,
    #[schemars(description = "true for sessions running in another app, like a terminal.")]
    live: Option<bool>,
    #[schemars(
        description = "Only sessions updated at or after this time: RFC 3339, like 2026-12-01T09:00:00Z, or a span back from now, like 30m, 6h or 7d."
    )]
    since: Option<String>,
    #[schemars(description = "Sessions to skip, for paging. Defaults to 0.")]
    offset: Option<usize>,
    #[schemars(description = "Sessions to return, newest first. Defaults to 20, at most 100.")]
    limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
struct RenameArgs {
    #[schemars(description = DEVICE)]
    device: Option<String>,
    harness: String,
    id: String,
    #[schemars(description = "New title.")]
    title: String,
}

#[derive(Deserialize, JsonSchema)]
struct ReadArgs {
    #[serde(flatten)]
    session: SessionArgs,
    #[schemars(
        description = "Turns to return, counted back from `before`. Omit to fill max_chars."
    )]
    turns: Option<usize>,
    #[schemars(
        description = "Index of the first turn not to return; turn 0 is the oldest. Pass the previous result's `from` to page back. Defaults to the newest turn."
    )]
    before: Option<usize>,
    #[schemars(
        description = "Maximum characters returned, newest kept. Defaults to 8000, at most 50000."
    )]
    max_chars: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
struct SendArgs {
    #[serde(flatten)]
    session: SessionArgs,
    #[schemars(description = "Prompt for the session's agent.")]
    text: String,
    #[schemars(
        description = "Asset refs from list_session_assets, from any session, to attach to the prompt."
    )]
    assets: Option<Vec<String>>,
    #[schemars(description = "Wait for the agent to finish its turn and return its reply.")]
    wait: Option<bool>,
    #[schemars(description = "Seconds to wait for the reply. Defaults to 120, at most 600.")]
    timeout: Option<u64>,
}

#[derive(Deserialize, JsonSchema)]
struct NewArgs {
    #[schemars(description = DEVICE)]
    device: Option<String>,
    #[schemars(
        description = "Harness id from list_harnesses, like claude-code or codex, or a profile id from list_profiles, like codex@work."
    )]
    harness: String,
    #[schemars(description = "Absolute folder on that device.")]
    cwd: String,
    #[schemars(description = "Model id or name, like opus or gpt-5.")]
    model: Option<String>,
    #[schemars(description = "Other config options by id, like {\"effort\": \"high\"}.")]
    options: Option<std::collections::BTreeMap<String, String>>,
    #[schemars(description = "First prompt.")]
    message: Option<String>,
    #[schemars(description = "Wait for the reply to the first prompt.")]
    wait: Option<bool>,
    #[schemars(description = "Seconds to wait for the reply. Defaults to 120, at most 600.")]
    timeout: Option<u64>,
}

#[derive(Deserialize, JsonSchema)]
struct OptionArgs {
    #[schemars(description = DEVICE)]
    device: Option<String>,
    harness: String,
    id: String,
    #[schemars(
        description = "Option id, name or category from list_session_options, like model or effort."
    )]
    option: String,
    #[schemars(description = "Choice value or name, or true/false for a switch.")]
    value: String,
}

#[derive(Deserialize, JsonSchema)]
struct HarnessArgs {
    #[schemars(description = DEVICE)]
    device: Option<String>,
    #[schemars(description = "Harness id from list_harnesses.")]
    harness: String,
}

#[tool_router]
impl Atrix {
    #[tool(
        description = "List paired devices with id, name, whether it is this device, and whether it answers now."
    )]
    async fn list_devices(&self) -> Result<String, String> {
        let mut checks = JoinSet::new();
        for remote in self.remotes().await? {
            let this = remote.id == self.host.id;
            checks.spawn(async move {
                let online = this
                    || matches!(
                        tokio::time::timeout(PING, remote.version()).await,
                        Ok(Ok(_))
                    );
                serde_json::json!({
                    "id": remote.id.to_string(),
                    "name": remote.name,
                    "this": this,
                    "online": online,
                })
            });
        }

        json(&checks.join_all().await)
    }

    #[tool(
        description = "Find agent sessions across devices by title, device, harness, folder, open or live state and update time. Newest first, paged with offset and limit."
    )]
    async fn find_sessions(
        &self,
        Parameters(args): Parameters<FindArgs>,
    ) -> Result<String, String> {
        let since = args.since.as_deref().map(since).transpose()?;
        let remotes = match args.device.as_deref() {
            Some(device) => vec![self.device(Some(device)).await?],
            None => self.remotes().await?,
        };

        let mut lists = JoinSet::new();
        for remote in remotes {
            lists.spawn(async move {
                let listed = tokio::time::timeout(LISTING, remote.sessions()).await;
                (remote, listed)
            });
        }

        let lower = |text: &Option<String>| text.as_deref().map(str::to_lowercase);
        let (title, harness, folder) = (
            lower(&args.title),
            lower(&args.harness),
            lower(&args.folder),
        );
        let mut found = Vec::new();
        let mut unreachable = Vec::new();
        for (remote, listed) in lists.join_all().await {
            let Ok(Ok(sessions)) = listed else {
                unreachable.push(remote.name.clone());
                continue;
            };
            found.extend(
                sessions
                    .into_iter()
                    .filter(|entry| {
                        title
                            .as_ref()
                            .is_none_or(|title| entry.label().to_lowercase().contains(title))
                            && harness
                                .as_ref()
                                .is_none_or(|harness| entry.harness.to_lowercase() == *harness)
                            && folder.as_ref().is_none_or(|folder| {
                                entry.cwd.to_string_lossy().to_lowercase().contains(folder)
                            })
                            && args.open.is_none_or(|open| entry.open == open)
                            && args.live.is_none_or(|live| entry.live == live)
                            && since
                                .is_none_or(|since| updated(entry).is_some_and(|at| at >= since))
                    })
                    .map(|entry| (updated(&entry), summary(&remote, &entry))),
            );
        }
        found.sort_by_key(|(at, _)| std::cmp::Reverse(*at));

        let total = found.len();
        let offset = args.offset.unwrap_or(0);
        let sessions: Vec<_> = found
            .into_iter()
            .skip(offset)
            .take(args.limit.unwrap_or(PAGE).clamp(1, PAGE_MAX))
            .map(|(_, summary)| summary)
            .collect();

        json(&serde_json::json!({
            "total": total,
            "offset": offset,
            "sessions": sessions,
            "unreachable": unreachable,
        }))
    }

    #[tool(
        description = "Get one session's title, folder, update time and open and live state, by uri or by device, harness and id."
    )]
    async fn get_session(
        &self,
        Parameters(args): Parameters<SessionArgs>,
    ) -> Result<String, String> {
        let (remote, session) = self.locate(args).await?;
        let entry = self.find(&remote, &session.harness, &session.id).await?;

        json(&summary(&remote, &entry))
    }

    #[tool(description = "Rename a session.")]
    async fn rename_session(
        &self,
        Parameters(args): Parameters<RenameArgs>,
    ) -> Result<String, String> {
        let remote = self.device(args.device.as_deref()).await?;
        let title = args.title.trim();
        if title.is_empty() {
            return Err("The title is empty; give a title with at least one character.".to_owned());
        }
        remote
            .retitle(&entry(args.harness, args.id), title)
            .await
            .map_err(fail(
                "rename it after its first turn, if its harness supports titles",
            ))?;

        Ok("renamed".to_owned())
    }

    #[tool(
        description = "Start a new session in a folder, optionally with a model, config options and a first prompt. With wait, returns the agent's reply too."
    )]
    async fn new_session(&self, Parameters(args): Parameters<NewArgs>) -> Result<String, String> {
        let remote = self.device(args.device.as_deref()).await?;
        let mut config: Vec<(String, String)> =
            args.options.unwrap_or_default().into_iter().collect();
        if let Some(model) = args.model {
            config.push(self.model_choice(&args.harness, &model));
        }
        let created = remote
            .create(&args.harness, &args.cwd, &config, self.mcp, None)
            .await
            .map_err(fail(
                "check the harness with list_harnesses and the folder path",
            ))?;

        let reply = match args.message.filter(|text| !text.trim().is_empty()) {
            Some(text) => {
                let wait = args.wait.unwrap_or(false).then(|| wait(args.timeout));
                room::send(&remote, &created, &text, Vec::new(), wait, self.attach())
                    .await
                    .map_err(fail("read the session with read_session to see its state"))?
            }
            None => None,
        };

        let mut result = summary(&remote, &created);
        if let Some(reply) = reply {
            result["reply"] = reply_json(&reply);
        }

        json(&result)
    }

    #[tool(description = "Resume a past session so its agent is live in Atrix.")]
    async fn resume_session(
        &self,
        Parameters(args): Parameters<SessionArgs>,
    ) -> Result<String, String> {
        let (remote, session) = self.locate(args).await?;
        let entry = self.find(&remote, &session.harness, &session.id).await?;
        let running = room::resume(&remote, &entry, self.attach())
            .await
            .map_err(fail("check the harness with list_harnesses and retry"))?;

        let mut result = summary(&remote, &entry);
        result["open"] = true.into();
        result["running"] = running.into();

        json(&result)
    }

    #[tool(
        description = "Close a session in Atrix and stop its agent. The session stays in history."
    )]
    async fn close_session(
        &self,
        Parameters(args): Parameters<SessionArgs>,
    ) -> Result<String, String> {
        let (remote, session) = self.locate(args).await?;
        remote
            .close(&session)
            .await
            .map_err(fail("check the device with list_devices"))?;

        Ok("closed".to_owned())
    }

    #[tool(
        description = "Send a prompt to a session's agent, by uri or by device, harness and id, resuming the session if needed. `assets` attaches images and files from list_session_assets. With wait, waits for the turn to end and returns the reply."
    )]
    async fn send_message(&self, Parameters(args): Parameters<SendArgs>) -> Result<String, String> {
        let (remote, session) = self.locate(args.session).await?;
        let wait = args.wait.unwrap_or(false).then(|| wait(args.timeout));
        let refs = args.assets.unwrap_or_default();
        let extra = self.forward(&remote, &session, &refs).await?;
        let reply = room::send(&remote, &session, &args.text, extra, wait, self.attach())
            .await
            .map_err(fail("check the session with get_session and retry"))?;

        match reply {
            Some(reply) => json(&reply_json(&reply)),
            None => Ok("sent".to_owned()),
        }
    }

    #[tool(
        description = "Read a session's transcript by turns, newest last, by uri or by device, harness and id. Page back with `before` set to the previous result's `from`."
    )]
    async fn read_session(&self, Parameters(args): Parameters<ReadArgs>) -> Result<String, String> {
        let (remote, session) = self.locate(args.session).await?;
        let written = if room::borrowed(&remote, &session).await {
            history::read(&remote, &session, u64::MAX)
                .await
                .map_err(fail("check the device with list_devices"))?
        } else {
            None
        };
        let log = match written.filter(|log| !log.lines.is_empty()) {
            Some(log) => log,
            None => self.peek(&remote, &session).await?,
        };
        let limit = args.max_chars.unwrap_or(READ_LIMIT).clamp(1, READ_MAX);
        let window = log.window(args.turns, args.before, limit);

        json(&serde_json::json!({
            "turns": window.turns,
            "from": window.from,
            "to": window.to,
            "running": log.running,
            "truncated": window.truncated,
            "transcript": window.transcript,
        }))
    }

    #[tool(description = "Stop the agent's running turn in a session.")]
    async fn cancel_turn(
        &self,
        Parameters(args): Parameters<SessionArgs>,
    ) -> Result<String, String> {
        let (remote, session) = self.locate(args).await?;
        let stopped = room::cancel(&remote, &session)
            .await
            .map_err(fail("check the session with get_session"))?;

        Ok(if stopped { "stopped" } else { "idle" }.to_owned())
    }

    #[tool(
        description = "List a session's config options, like model and effort, with current values and choices."
    )]
    async fn list_session_options(
        &self,
        Parameters(args): Parameters<SessionArgs>,
    ) -> Result<String, String> {
        let (remote, session) = self.locate(args).await?;
        let log = self.peek(&remote, &session).await?;

        json(&log.options.iter().map(describe_option).collect::<Vec<_>>())
    }

    #[tool(
        description = "Change a session's config option, like model or effort. Returns the updated options."
    )]
    async fn set_session_option(
        &self,
        Parameters(args): Parameters<OptionArgs>,
    ) -> Result<String, String> {
        let remote = self.device(args.device.as_deref()).await?;
        let session = entry(args.harness, args.id);
        let borrowed = room::borrowed(&remote, &session).await;
        let log = history::load(&remote, &session, self.attach())
            .await
            .map_err(fail("check the session with get_session"))?;
        let changed = match pick(&log.options, &args.option, &args.value) {
            Ok((option, value)) => room::configure(&remote, &session, option, value)
                .await
                .map_err(fail("check the value with list_session_options and retry")),
            Err(error) => Err(error),
        };
        if borrowed {
            room::give_back(&remote, &session, &log).await;
        }
        let options = changed?;

        json(&options.iter().map(describe_option).collect::<Vec<_>>())
    }

    #[tool(
        description = "List harnesses installed on a device with version, available update, and whether open sessions need a restart."
    )]
    async fn list_harnesses(
        &self,
        Parameters(args): Parameters<DeviceArgs>,
    ) -> Result<String, String> {
        let remote = self.device(args.device.as_deref()).await?;
        let agents = remote
            .agents()
            .await
            .map_err(fail("check the device with list_devices"))?;
        let listed: Vec<_> = agents
            .iter()
            .map(|agent| {
                serde_json::json!({
                    "harness": agent.harness,
                    "version": agent.version,
                    "update": agent.update,
                    "needs_restart": agent.stale,
                    "plan": agent.plan,
                    "limits": agent.limits,
                })
            })
            .collect();

        json(&listed)
    }

    #[tool(
        description = "Restart a harness and resume its open sessions. Works on this device only."
    )]
    async fn restart_harness(
        &self,
        Parameters(args): Parameters<HarnessArgs>,
    ) -> Result<String, String> {
        let remote = self.device(args.device.as_deref()).await?;
        remote
            .restart(&args.harness)
            .await
            .map_err(fail("check the harness id with list_harnesses"))?;

        Ok("restarted".to_owned())
    }

    #[tool(description = "Upgrade a harness to its latest version. Works on this device only.")]
    async fn upgrade_harness(
        &self,
        Parameters(args): Parameters<HarnessArgs>,
    ) -> Result<String, String> {
        let remote = self.device(args.device.as_deref()).await?;
        remote
            .upgrade(&args.harness)
            .await
            .map_err(fail("check the harness id with list_harnesses"))?;

        Ok("upgraded".to_owned())
    }
}

#[tool_handler(name = "atrix", router = self.tools)]
impl ServerHandler for Atrix {}

impl Atrix {
    fn attach(&self) -> Option<bool> {
        self.mcp.then_some(true)
    }

    async fn peek(&self, remote: &Remote, session: &SessionEntry) -> Result<Log, String> {
        let borrowed = room::borrowed(remote, session).await;
        let log = history::load(remote, session, self.attach())
            .await
            .map_err(fail("check the session with get_session"))?;
        if borrowed {
            room::give_back(remote, session, &log).await;
        }

        Ok(log)
    }

    async fn actor(&self) -> Actor {
        let mut harness = std::env::var("ATRIX_HARNESS").unwrap_or_else(|_| "agent".to_owned());
        let mut model = None;

        if let Ok(room) = std::env::var("ATRIX_ROOM")
            && let Ok(Some((serving, id))) = self.host.room(&room).await
        {
            let session = entry(serving.clone(), id);
            let status = self.host.status(&session).await.ok().flatten();
            model = match status.and_then(|status| model_of(&status.options)) {
                Some(model) => Some(model),
                None => history::load(&self.host, &session, None)
                    .await
                    .ok()
                    .and_then(|log| model_of(&log.options)),
            };
            harness = serving;
        }

        Actor::Agent {
            model: model.unwrap_or_else(|| harness.clone()),
            harness,
            device: self.host.name.clone(),
        }
    }

    async fn remotes(&self) -> Result<Vec<Remote>, String> {
        let members = self
            .host
            .devices()
            .await
            .map_err(fail("check that Atrix is running"))?;
        let mut remotes: Vec<Remote> = members
            .iter()
            .filter_map(Member::remote)
            .filter(|remote| remote.id != self.host.id)
            .collect();
        remotes.insert(0, self.host.clone());

        Ok(remotes)
    }

    async fn device(&self, wanted: Option<&str>) -> Result<Remote, String> {
        let Some(wanted) = wanted.map(str::trim).filter(|wanted| !wanted.is_empty()) else {
            return Ok(self.host.clone());
        };

        self.remotes()
            .await?
            .into_iter()
            .find(|remote| {
                remote.id.to_string() == wanted || remote.name.eq_ignore_ascii_case(wanted)
            })
            .ok_or_else(|| format!("No device is named {wanted}; call list_devices for the names."))
    }

    async fn locate(&self, args: SessionArgs) -> Result<(Remote, SessionEntry), String> {
        let uri = args
            .uri
            .as_deref()
            .map(str::trim)
            .filter(|uri| !uri.is_empty());
        let (device, harness, id) = match uri {
            Some(uri) => {
                let at = SessionUri::parse(uri).ok_or_else(|| {
                    format!(
                        "{uri} is not a session uri; pass atrix://session/<device id>/<harness>/<session id>."
                    )
                })?;
                (Some(at.device), at.harness, at.id)
            }
            None => match (args.harness, args.id) {
                (Some(harness), Some(id)) => (args.device, harness, id),
                _ => return Err("Pass a session uri, or a harness and an id.".to_owned()),
            },
        };
        let remote = self.device(device.as_deref()).await?;

        Ok((remote, entry(harness, id)))
    }

    async fn find(&self, remote: &Remote, harness: &str, id: &str) -> Result<SessionEntry, String> {
        remote
            .entry(harness, id)
            .await
            .map_err(fail("check the device with list_devices"))?
            .ok_or_else(|| {
                format!(
                    "No {harness} session {id} is on {}; find it with find_sessions.",
                    remote.name
                )
            })
    }

    fn model_choice(&self, harness: &str, wanted: &str) -> (String, String) {
        let option = self.remembered.get(harness).and_then(|options| {
            options
                .iter()
                .find(|option| option.category == Some(SessionConfigOptionCategory::Model))
        });
        let Some(option) = option else {
            return ("model".to_owned(), wanted.to_owned());
        };
        let value = match &option.kind {
            SessionConfigKind::Select(select) => choice(&choices(&select.options), wanted)
                .map_or_else(|| wanted.to_owned(), |choice| choice.value.0.to_string()),
            _ => wanted.to_owned(),
        };

        (option.id.0.to_string(), value)
    }
}

fn entry(harness: String, id: String) -> SessionEntry {
    SessionEntry {
        harness,
        id,
        cwd: PathBuf::new(),
        title: None,
        updated_at: None,
        open: false,
        live: false,
        embeds: false,
        remote: None,
    }
}

fn summary(remote: &Remote, entry: &SessionEntry) -> serde_json::Value {
    let uri = SessionUri {
        device: remote.id.to_string(),
        harness: entry.harness.clone(),
        id: entry.id.clone(),
    };

    serde_json::json!({
        "uri": uri.to_string(),
        "device": remote.name,
        "device_id": remote.id.to_string(),
        "harness": entry.harness,
        "id": entry.id,
        "title": entry.title,
        "cwd": entry.cwd,
        "updated_at": entry.updated_at,
        "open": entry.open,
        "live": entry.live,
    })
}

fn updated(entry: &SessionEntry) -> Option<jiff::Timestamp> {
    entry.updated_at.as_deref()?.parse().ok()
}

fn since(text: &str) -> Result<jiff::Timestamp, String> {
    let text = text.trim();
    let invalid = || {
        format!(
            "The time {text} is not valid; use RFC 3339 like 2026-12-01T09:00:00Z or a span like 6h."
        )
    };
    if let Ok(at) = text.parse() {
        return Ok(at);
    }

    let unit = text.chars().last().ok_or_else(invalid)?;
    let count: i64 = text[..text.len() - unit.len_utf8()]
        .trim()
        .parse()
        .map_err(|_| invalid())?;
    let minutes = match unit {
        'm' => count,
        'h' => count.saturating_mul(60),
        'd' => count.saturating_mul(24 * 60),
        _ => return Err(invalid()),
    };

    let back = minutes
        .checked_mul(60)
        .map(jiff::SignedDuration::from_secs)
        .ok_or_else(invalid)?;

    jiff::Timestamp::now()
        .checked_sub(back)
        .map_err(|_| invalid())
}

fn wait(timeout: Option<u64>) -> Duration {
    Duration::from_secs(timeout.unwrap_or(REPLY_WAIT).clamp(1, REPLY_MAX))
}

fn reply_json(reply: &room::Reply) -> serde_json::Value {
    serde_json::json!({
        "done": reply.done,
        "stop": reply.stop,
        "reply": reply.text,
    })
}

fn choices(options: &SessionConfigSelectOptions) -> Vec<SessionConfigSelectOption> {
    match options {
        SessionConfigSelectOptions::Ungrouped(options) => options.clone(),
        SessionConfigSelectOptions::Grouped(groups) => groups
            .iter()
            .flat_map(|group| group.options.iter().cloned())
            .collect(),
        _ => Vec::new(),
    }
}

fn choice<'a>(
    choices: &'a [SessionConfigSelectOption],
    wanted: &str,
) -> Option<&'a SessionConfigSelectOption> {
    choices
        .iter()
        .find(|choice| *choice.value.0 == *wanted)
        .or_else(|| {
            choices.iter().find(|choice| {
                choice.value.0.eq_ignore_ascii_case(wanted)
                    || choice.name.eq_ignore_ascii_case(wanted)
            })
        })
}

fn category(option: &SessionConfigOption) -> Option<String> {
    let category = serde_json::to_value(option.category.as_ref()?).ok()?;

    category.as_str().map(str::to_owned)
}

fn describe_option(option: &SessionConfigOption) -> serde_json::Value {
    let mut described = serde_json::json!({
        "id": option.id.0.to_string(),
        "name": option.name,
        "category": category(option),
    });
    match &option.kind {
        SessionConfigKind::Select(select) => {
            described["current"] = select.current_value.0.to_string().into();
            described["choices"] = choices(&select.options)
                .iter()
                .map(|choice| serde_json::json!({ "value": choice.value.0.to_string(), "name": choice.name }))
                .collect();
        }
        SessionConfigKind::Boolean(boolean) => {
            described["current"] = boolean.current_value.into();
            described["choices"] = serde_json::json!([true, false]);
        }
        _ => {}
    }

    described
}

fn pick(
    options: &[SessionConfigOption],
    wanted: &str,
    value: &str,
) -> Result<(SessionConfigId, SessionConfigOptionValue), String> {
    let wanted = wanted.trim();
    let option = options
        .iter()
        .find(|option| {
            *option.id.0 == *wanted
                || option.name.eq_ignore_ascii_case(wanted)
                || category(option).is_some_and(|category| category.eq_ignore_ascii_case(wanted))
        })
        .ok_or_else(|| {
            format!("The session has no option {wanted}; call list_session_options for the ids.")
        })?;
    let value = match &option.kind {
        SessionConfigKind::Select(select) => {
            let choices = choices(&select.options);
            let picked = choice(&choices, value.trim()).ok_or_else(|| {
                format!(
                    "{} has no choice {value}; call list_session_options for the choices.",
                    option.name
                )
            })?;
            SessionConfigOptionValue::from(picked.value.clone())
        }
        SessionConfigKind::Boolean(_) => match value.trim().to_ascii_lowercase().as_str() {
            "true" | "on" | "yes" => SessionConfigOptionValue::from(true),
            "false" | "off" | "no" => SessionConfigOptionValue::from(false),
            _ => return Err(format!("{} is a switch; pass true or false.", option.name)),
        },
        _ => {
            return Err(format!(
                "{} cannot be changed from here; change it in Atrix.",
                option.name
            ));
        }
    };

    Ok((option.id.clone(), value))
}

fn model_of(options: &[SessionConfigOption]) -> Option<String> {
    let option = options
        .iter()
        .find(|option| option.category == Some(SessionConfigOptionCategory::Model))?;
    let SessionConfigKind::Select(select) = &option.kind else {
        return None;
    };
    let current = select.current_value.0.to_string();

    Some(
        choices(&select.options)
            .iter()
            .find(|choice| choice.value == select.current_value)
            .map_or(current, |choice| choice.name.clone()),
    )
}

fn json(value: &impl serde::Serialize) -> Result<String, String> {
    serde_json::to_string_pretty(value)
        .map_err(|error| format!("The result could not be encoded ({error}); try again."))
}

fn fail(next: &str) -> impl FnOnce(anyhow::Error) -> String + '_ {
    move |error| {
        let cause = format!("{error:#}")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let mut chars = cause.chars();
        let cause = chars
            .next()
            .map(|first| first.to_uppercase().chain(chars).collect::<String>())
            .unwrap_or_default();

        format!("{cause}; {next}.")
    }
}
