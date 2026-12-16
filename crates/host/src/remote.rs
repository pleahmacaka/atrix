use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use acp_room::attach;
use agent_client_protocol::v1::schema::{ContentBlock, McpServer, SystemPrompt};
use anyhow::Context;
use atrix_client::remote::{Answers, Call, Workspace};
use atrix_client::{FAILED, SessionEntry};
use atrix_remote::Manager;
use futures_util::StreamExt;
use serde_json::json;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::ErrorResponse;
use tokio_tungstenite::tungstenite::http::StatusCode;

use crate::{lock, reject};

mod exec;

const FOLDER: &str = "remote";

const LIST: &str = "workspaces.json";

pub const SERVER: &str = "remote";

const CLAUDE: &str = "claude-code";

const CODEX: &str = "codex";

const EXEC_URL: &str = "CODEX_EXEC_SERVER_URL";

const CLAUDE_LEAD: &str = "You work on a remote machine over SSH. Its files are not on this \
    computer, so use the mcp__remote__ tools (Read, Write, Edit, Bash, BashOutput, KillShell, \
    Grep, Glob, LS) for every file and command; they run on the remote machine. Paths are \
    absolute paths on the remote machine.";

pub const FLAG: &str = "--remote-mcp";

const BUILT_INS: [&str; 4] = ["Task", "WebFetch", "WebSearch", "TodoWrite"];

const READ_ONLY: [&str; 5] = ["Read", "Grep", "Glob", "LS", "BashOutput"];

pub struct Remotes {
    dir: PathBuf,
    saved: Mutex<()>,
    pub manager: Arc<Manager>,
    exec: exec::Servers,
    dressing: Mutex<HashMap<String, String>>,
}

impl Remotes {
    pub fn new(dir: &Path) -> Self {
        let manager = Arc::new(Manager::default());

        Self {
            dir: dir.join(FOLDER),
            saved: Mutex::new(()),
            manager: manager.clone(),
            exec: exec::Servers::new(manager),
            dressing: Mutex::new(HashMap::new()),
        }
    }

    fn load(&self) -> Vec<Workspace> {
        std::fs::read_to_string(self.dir.join(LIST))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub async fn list(&self) -> Vec<Workspace> {
        let connected = self.manager.connected().await;

        self.load()
            .into_iter()
            .map(|workspace| Workspace {
                connected: connected.contains(&workspace.id),
                ..workspace
            })
            .collect()
    }

    pub fn find(&self, id: &str) -> Option<Workspace> {
        self.load().into_iter().find(|workspace| workspace.id == id)
    }

    pub async fn save(&self, mut wanted: Workspace) -> anyhow::Result<Workspace> {
        wanted.host = wanted.host.trim().to_owned();
        wanted.user = wanted.user.trim().to_owned();
        wanted.root = wanted.root.trim().to_owned();
        wanted.jump = wanted.jump.trim().to_owned();
        wanted.connected = false;
        anyhow::ensure!(!wanted.host.is_empty(), "Enter a host name.");
        anyhow::ensure!(
            wanted.root.starts_with('/'),
            "Enter the folder as an absolute path, like /home/me/project."
        );
        if wanted.root.len() > 1 {
            wanted.root = wanted.root.trim_end_matches('/').to_owned();
        }

        let edited = {
            let _saving = lock(&self.saved);
            let mut list = self.load();
            if let Some(known) = list
                .iter()
                .find(|known| known.id != wanted.id && known.same_place(&wanted))
            {
                return Ok(known.clone());
            }
            let edited = match list.iter_mut().find(|known| known.id == wanted.id) {
                Some(known) => {
                    *known = wanted.clone();
                    true
                }
                None => {
                    wanted.id = uuid::Uuid::new_v4().simple().to_string()[..12].to_owned();
                    list.push(wanted.clone());
                    false
                }
            };
            self.store(&list)?;
            edited
        };
        if edited {
            self.manager.disconnect(&wanted.id).await;
        }

        Ok(wanted)
    }

    pub async fn remove(&self, id: &str) -> anyhow::Result<()> {
        {
            let _saving = lock(&self.saved);
            let mut list = self.load();
            list.retain(|known| known.id != id);
            self.store(&list)?;
        }
        self.manager.disconnect(id).await;

        Ok(())
    }

    fn store(&self, list: &[Workspace]) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        std::fs::write(self.dir.join(LIST), serde_json::to_string_pretty(list)?)?;

        Ok(())
    }

    pub fn of(&self, cwd: &Path) -> Option<Workspace> {
        self.find(id_of(cwd)?)
    }

    pub async fn prepare(
        &self,
        options: &mut attach::Options,
        workspace: &Workspace,
        harness: &str,
        room: &str,
        server: Option<McpServer>,
    ) -> anyhow::Result<()> {
        let standin = self.dir.join(&workspace.id);
        std::fs::create_dir_all(&standin)?;
        let standin = std::path::absolute(&standin)?;

        match atrix_client::split(harness).0 {
            CLAUDE => {
                let server =
                    server.context("cannot find the Atrix program to serve remote tools")?;
                let context = self.manager.context(workspace, CLAUDE_LEAD).await?;
                let allowed: Vec<String> = READ_ONLY
                    .iter()
                    .map(|tool| format!("mcp__{SERVER}__{tool}"))
                    .collect();
                let meta = json!({
                    "claudeCode": {
                        "options": {
                            "tools": BUILT_INS,
                            "allowedTools": allowed,
                        }
                    },
                    "systemPrompt": {
                        "append": context,
                        "excludeDynamicSections": true,
                    }
                });
                options.meta = meta.as_object().cloned();
                options.mcp_servers.push(server);
            }
            CODEX => {
                let lead = format!(
                    "You work on a remote machine over SSH. Your working folder {} is the \
                     folder {} on that machine: every command, file read and patch runs there. \
                     Use paths relative to the working folder.",
                    standin.display(),
                    workspace.root
                );
                let context = self.manager.context(workspace, &lead).await?;
                let url = self.exec.open(room, workspace, &standin).await?;
                lock(&self.dressing).insert(options.url.clone(), url);
                options.system_prompt = Some(SystemPrompt::new(vec![ContentBlock::from(context)]));
            }
            _ => anyhow::bail!("SSH workspaces run Claude Code or Codex; pick one and retry."),
        }
        options.cwd = standin;

        Ok(())
    }

    pub fn dress(&self, detected: &mut tackroom::Detected, room: &str) {
        if let Some(url) = lock(&self.dressing).remove(room) {
            detected.install.env.insert(EXEC_URL.to_owned(), url);
        }
    }

    pub fn forget(&self, room: &str) {
        self.manager.forget(room);
        self.exec.forget(room);
    }
}

async fn body<S>(ws: &mut WebSocketStream<S>) -> anyhow::Result<String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(text))) => return Ok(text.to_string()),
            Some(Ok(_)) => {}
            Some(Err(error)) => return Err(error.into()),
            None => anyhow::bail!("the caller left before sending the request"),
        }
    }
}

pub(crate) enum Request {
    List,
    Save,
    Remove(String),
    Connect(String),
    Tool(String, String),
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
        "remotes" => Ok(Request::List),
        "remote_add" => Ok(Request::Save),
        "remote_remove" => Ok(Request::Remove(given("remote")?)),
        "remote_connect" => Ok(Request::Connect(given("remote")?)),
        "remote_tool" => Ok(Request::Tool(given("remote")?, given("room")?)),
        _ => Err(reject(StatusCode::NOT_FOUND, "no such path")),
    }
}

impl Remotes {
    pub(crate) async fn serve<S>(
        &self,
        request: Request,
        ws: &mut WebSocketStream<S>,
    ) -> anyhow::Result<String>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        Ok(match request {
            Request::List => serde_json::to_string(&self.list().await)?,
            Request::Save => {
                let wanted: Workspace = serde_json::from_str(&body(ws).await?)?;
                match self.save(wanted).await {
                    Ok(workspace) => serde_json::to_string(&workspace)?,
                    Err(error) => format!("{FAILED}{error:#}"),
                }
            }
            Request::Remove(id) => match self.remove(&id).await {
                Ok(()) => "ok".to_owned(),
                Err(error) => format!("{FAILED}{error:#}"),
            },
            Request::Connect(id) => {
                let answers: Answers = serde_json::from_str(&body(ws).await?)?;
                let Some(workspace) = self.find(&id) else {
                    return Ok(format!("{FAILED}This SSH workspace no longer exists."));
                };
                match self.manager.connect(&workspace, &answers).await {
                    Ok(None) => "ok".to_owned(),
                    Ok(Some(prompt)) => serde_json::to_string(&prompt)?,
                    Err(error) => format!("{FAILED}{error:#}"),
                }
            }
            Request::Tool(id, room) => {
                let call: Call = serde_json::from_str(&body(ws).await?)?;
                let answer = match self.find(&id) {
                    Some(workspace) => {
                        self.manager
                            .call(&workspace, &room, &call.tool, call.args)
                            .await
                    }
                    None => Err("This SSH workspace no longer exists.".to_owned()),
                };
                serde_json::to_string(&answer)?
            }
        })
    }
}

impl Remotes {
    pub async fn tag(&self, sessions: &mut [SessionEntry]) {
        let workspaces = self.list().await;
        for entry in sessions {
            entry.remote = id_of(&entry.cwd)
                .and_then(|id| workspaces.iter().find(|workspace| workspace.id == id))
                .cloned()
                .map(Box::new);
        }
    }
}

fn id_of(cwd: &Path) -> Option<&str> {
    let id = cwd.file_name()?.to_str()?;

    (cwd.parent()?.file_name()? == FOLDER).then_some(id)
}
