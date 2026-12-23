pub mod args;
mod exec;
mod files;
mod link;
mod multiline;
mod shell;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

pub use atrix_client::remote::{Answers, Prompt, Trust, Workspace};
pub use exec::Exec;
use serde_json::Value;

use crate::link::{Keys, Link, Trusted};

const CONTEXT_LIMIT: usize = 16 * 1024;

#[derive(Default)]
struct Session {
    cwd: Option<String>,
    read: HashMap<String, Option<u32>>,
}

#[derive(Default)]
pub struct Manager {
    links: Mutex<HashMap<String, Arc<Link>>>,
    dials: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    trusted: Trusted,
    keys: Keys,
    sessions: Mutex<HashMap<String, Arc<tokio::sync::Mutex<Session>>>>,
}

impl Manager {
    pub async fn connect(
        &self,
        target: &Workspace,
        answers: &Answers,
    ) -> anyhow::Result<Option<Prompt>> {
        let _dialing = self.dial(&target.id).await;
        if self.connected().contains(&target.id) {
            return Ok(None);
        }

        match Link::open(target, answers, &self.trusted, &self.keys).await? {
            Ok(link) => {
                lock(&self.links).insert(target.id.clone(), Arc::new(link));
                Ok(None)
            }
            Err(prompt) => Ok(Some(prompt)),
        }
    }

    async fn dial(&self, id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let dial = lock(&self.dials).entry(id.to_owned()).or_default().clone();

        dial.lock_owned().await
    }

    pub fn connected(&self) -> HashSet<String> {
        lock(&self.links)
            .iter()
            .filter(|(_, link)| !link.is_closed())
            .map(|(id, _)| id.clone())
            .collect()
    }

    async fn link(&self, target: &Workspace) -> anyhow::Result<Arc<Link>> {
        if let Some(prompt) = self.connect(target, &Answers::default()).await? {
            let host = &target.host;
            match prompt {
                Prompt::HostKey { changed: true, .. } => {
                    anyhow::bail!("the host key of {host} changed; check ~/.ssh/known_hosts")
                }
                _ => anyhow::bail!("{host} is not connected; connect to it in Atrix first"),
            }
        }

        lock(&self.links)
            .get(&target.id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("{} is not connected", target.host))
    }

    pub async fn exec(
        &self,
        target: &Workspace,
        standin: &str,
        out: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> anyhow::Result<Exec> {
        Ok(Exec::new(self.link(target).await?, standin, out))
    }

    pub async fn disconnect(&self, id: &str) {
        let _dialing = self.dial(id).await;
        let link = lock(&self.links).remove(id);
        if let Some(link) = link {
            link.close().await;
        }
    }

    pub async fn close_all(&self) {
        let links: Vec<Arc<Link>> = lock(&self.links).drain().map(|(_, link)| link).collect();
        for link in links {
            link.close().await;
        }
    }

    pub fn forget(&self, room: &str) {
        lock(&self.sessions).remove(room);
    }

    pub async fn context(&self, target: &Workspace, lead: &str) -> anyhow::Result<String> {
        let link = self.link(target).await?;
        let root = quote(&link.root);
        let status = format!("git -C {root} status -sb 2>/dev/null | head -n 40");
        let guides = ["CLAUDE.md", "AGENTS.md"]
            .map(|name| format!("{}/{name}", link.root.trim_end_matches('/')));
        let (status, claude, agents) = tokio::join!(
            link.run(&status, std::time::Duration::from_secs(15)),
            link.sftp.read(guides[0].as_str()),
            link.sftp.read(guides[1].as_str()),
        );
        let status = status
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
            .unwrap_or_default();

        let mut text = format!(
            "{lead}\n\nHost: {}\nSystem: {}\nShell: {}\nProject root: {}\n",
            target.host, link.system, link.shell, link.root
        );
        if !status.is_empty() {
            text.push_str(&format!("\nGit status:\n{status}\n"));
        }
        for (path, bytes) in guides.iter().zip([claude, agents]) {
            if let Ok(bytes) = bytes {
                let content = String::from_utf8_lossy(&bytes);
                let content: String = content.chars().take(CONTEXT_LIMIT).collect();
                text.push_str(&format!("\nContents of {path}:\n\n{content}\n"));
            }
        }

        Ok(text)
    }

    pub async fn call(
        &self,
        target: &Workspace,
        room: &str,
        tool: &str,
        args: Value,
    ) -> Result<String, String> {
        let link = self
            .link(target)
            .await
            .map_err(|error| format!("{error:#}"))?;
        let session = lock(&self.sessions)
            .entry(room.to_owned())
            .or_default()
            .clone();
        let parse = |error: serde_json::Error| format!("Invalid arguments for {tool}: {error}");

        match tool {
            "Read" => files::read(&link, &session, parsed(args).map_err(parse)?).await,
            "Write" => {
                let args = parsed(args).map_err(parse)?;
                files::write(&link, &mut *session.lock().await, args).await
            }
            "Edit" => {
                let args = parsed(args).map_err(parse)?;
                files::edit(&link, &mut *session.lock().await, args).await
            }
            "LS" => files::list(&link, parsed(args).map_err(parse)?).await,
            "Bash" => {
                let args = parsed(args).map_err(parse)?;
                shell::bash(&link, &mut *session.lock().await, args).await
            }
            "BashOutput" => shell::output(&link, parsed(args).map_err(parse)?),
            "KillShell" => shell::kill(&link, parsed(args).map_err(parse)?).await,
            "Grep" => shell::grep(&link, parsed(args).map_err(parse)?).await,
            "Glob" => shell::glob(&link, parsed(args).map_err(parse)?).await,
            _ => Err(format!("No remote tool is named {tool}.")),
        }
    }
}

fn parsed<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, serde_json::Error> {
    serde_json::from_value(args)
}

pub(crate) fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
