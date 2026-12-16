use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::replica::Shelf;
use crate::{DENIED, FAILED, Remote, SessionEntry};

pub const EVERYTHING: &str = "everything";

pub const DEFAULT_HARNESS: &str = "claude-code";

const LEGACY_FOLDERS: &str = "chat";

pub const CHANNELS: Shelf = Shelf {
    name: "bot",
    root,
    suffix: ".json",
    identity,
    guard,
    prepare,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub harness: String,
    pub owner: String,
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub updated: i64,
}

impl Channel {
    #[must_use]
    pub fn key(&self) -> String {
        key(&self.id)
    }

    #[must_use]
    pub fn entry(&self, cwd: PathBuf) -> Option<SessionEntry> {
        Some(SessionEntry {
            harness: self.harness.clone(),
            id: self.session.clone()?,
            cwd,
            title: Some(self.name.clone()),
            updated_at: None,
            open: false,
            live: false,
            embeds: false,
            remote: None,
        })
    }
}

#[must_use]
pub fn key(id: &str) -> String {
    format!("{id}{}", CHANNELS.suffix)
}

#[must_use]
pub fn valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[must_use]
pub fn folders(dir: &Path) -> PathBuf {
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());

    match (dir.parent(), dir.file_name()) {
        (Some(parent), Some(name)) => parent.join(format!("{}-channels", name.to_string_lossy())),
        _ => dir.join(LEGACY_FOLDERS),
    }
}

#[must_use]
pub fn legacy_folders(dir: &Path) -> PathBuf {
    std::path::absolute(dir)
        .unwrap_or_else(|_| dir.to_path_buf())
        .join(LEGACY_FOLDERS)
}

#[must_use]
pub fn folder(dir: &Path, id: &str) -> PathBuf {
    let moved = folders(dir).join(id);
    let legacy = legacy_folders(dir).join(id);

    if !moved.exists() && legacy.is_dir() {
        legacy
    } else {
        moved
    }
}

#[must_use]
pub fn channel_of(dir: &Path, path: &Path) -> Option<String> {
    let parent = path.parent()?;
    let id = path.file_name()?.to_str()?;
    let inside = [folders(dir), legacy_folders(dir)].contains(&parent.to_path_buf());

    (inside && valid(id)).then(|| id.to_owned())
}

fn root(dir: &Path) -> PathBuf {
    dir.join("bot")
}

fn guard(_: &Path, key: &str) -> anyhow::Result<()> {
    let id = key.strip_suffix(CHANNELS.suffix).unwrap_or(key);
    anyhow::ensure!(valid(id), "The channel {id} has an invalid id.");

    Ok(())
}

fn prepare(_: &Path) -> anyhow::Result<()> {
    Ok(())
}

fn identity(text: &str) -> Option<(String, i64)> {
    let channel: Channel = serde_json::from_str(text).ok()?;

    Some((channel.id, channel.updated))
}

#[derive(Debug, Clone, Default)]
pub struct Change<'a> {
    pub id: Option<&'a str>,
    pub name: Option<&'a str>,
    pub harness: Option<&'a str>,
    pub owner: Option<&'a str>,
}

impl Remote {
    pub async fn channels(&self) -> anyhow::Result<Vec<Channel>> {
        let answer = self.ask("bot", &[]).await?;

        Ok(serde_json::from_str(self.answered(&answer)?)?)
    }

    pub async fn put_channel(&self, change: &Change<'_>) -> anyhow::Result<Channel> {
        let fields = [
            ("id", change.id),
            ("name", change.name),
            ("harness", change.harness),
            ("owner", change.owner),
        ];
        let params: Vec<(&str, &str)> = fields
            .into_iter()
            .filter_map(|(name, value)| Some((name, value?)))
            .collect();
        let answer = self.ask("bot_put", &params).await?;

        Ok(serde_json::from_str(self.answered(&answer)?)?)
    }

    pub async fn drop_channel(&self, id: &str) -> anyhow::Result<()> {
        let answer = self.ask("bot_drop", &[("id", id)]).await?;
        self.answered(&answer)?;

        Ok(())
    }

    pub async fn open_channel(&self, id: &str, fresh: bool) -> anyhow::Result<SessionEntry> {
        let fresh = if fresh { "1" } else { "0" };
        let answer = self
            .ask("bot_open", &[("id", id), ("fresh", fresh)])
            .await?;

        if answer == DENIED {
            let name = &self.name;
            return Err(Refused(format!(
                "{name} does not trust this device yet. Trust it in Settings on {name}, then open this channel again."
            ))
            .into());
        }
        if let Some(error) = answer.strip_prefix(FAILED) {
            return Err(Refused(error.to_owned()).into());
        }

        Ok(serde_json::from_str(&answer)?)
    }
}

#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}
