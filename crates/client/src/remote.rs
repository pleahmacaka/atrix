use serde::{Deserialize, Serialize};

use crate::{FAILED, Remote, post};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    pub id: String,
    pub host: String,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub port: Option<u16>,
    pub root: String,
    #[serde(default)]
    pub jump: String,
    #[serde(default)]
    pub connected: bool,
}

impl Workspace {
    #[must_use]
    pub fn label(&self) -> String {
        match self.user.trim() {
            "" => self.host.clone(),
            user => format!("{user}@{}", self.host),
        }
    }

    #[must_use]
    pub fn name(&self) -> String {
        let folder = self
            .root
            .rsplit('/')
            .find(|part| !part.is_empty())
            .unwrap_or("/");

        format!("{}:{folder}", self.host)
    }

    #[must_use]
    pub fn same_place(&self, other: &Self) -> bool {
        self.host == other.host
            && self.user == other.user
            && self.port == other.port
            && self.root.trim_end_matches('/') == other.root.trim_end_matches('/')
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "prompt", rename_all = "snake_case")]
pub enum Prompt {
    HostKey { fingerprint: String, changed: bool },
    Passphrase { key: String, wrong: bool },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Answers {
    #[serde(default)]
    pub trust: Option<Trust>,
    #[serde(default)]
    pub passphrase: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Trust {
    pub fingerprint: String,
    pub always: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Call {
    pub tool: String,
    pub args: serde_json::Value,
}

impl Remote {
    pub async fn workspaces(&self) -> anyhow::Result<Vec<Workspace>> {
        Ok(serde_json::from_str(&self.ask("remotes", &[]).await?)?)
    }

    pub async fn add_workspace(&self, workspace: &Workspace) -> anyhow::Result<Workspace> {
        let url = self.url("remote_add", &[]).await?;
        let answer = post(url, Some(serde_json::to_string(workspace)?)).await?;

        Ok(serde_json::from_str(self.answered(&answer)?)?)
    }

    pub async fn remove_workspace(&self, id: &str) -> anyhow::Result<()> {
        let answer = self.ask("remote_remove", &[("remote", id)]).await?;
        self.answered(&answer)?;

        Ok(())
    }

    pub async fn connect_workspace(
        &self,
        id: &str,
        answers: &Answers,
    ) -> anyhow::Result<Option<Prompt>> {
        let url = self.url("remote_connect", &[("remote", id)]).await?;
        let answer = post(url, Some(serde_json::to_string(answers)?)).await?;

        match self.answered(&answer)? {
            "ok" => Ok(None),
            prompt => Ok(Some(serde_json::from_str(prompt)?)),
        }
    }

    pub async fn remote_tool(
        &self,
        workspace: &str,
        room: &str,
        call: &Call,
    ) -> anyhow::Result<Result<String, String>> {
        let url = self
            .url("remote_tool", &[("remote", workspace), ("room", room)])
            .await?;
        let answer = post(url, Some(serde_json::to_string(call)?)).await?;
        if let Some(error) = answer.strip_prefix(FAILED) {
            anyhow::bail!("{error}");
        }

        Ok(serde_json::from_str(&answer)?)
    }
}
