use std::path::Path;

use agent_client_protocol::v1::schema::SessionConfigOption;
use serde::{Deserialize, Serialize};

use crate::{Remote, SessionEntry};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct File {
    pub name: String,
    pub path: String,
    pub mime: Option<String>,
    pub size: u64,
    pub data: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Accepts {
    pub image: bool,
    pub audio: bool,
    pub embedded: bool,
}

impl Remote {
    pub async fn asset(&self, entry: &SessionEntry, path: &str) -> anyhow::Result<File> {
        let params = [
            ("harness", entry.harness.as_str()),
            ("id", entry.id.as_str()),
            ("path", path),
        ];
        let answer = self.ask("asset", &params).await?;

        Ok(serde_json::from_str(self.answered(&answer)?)?)
    }

    pub async fn accepts(&self, harness: &str) -> anyhow::Result<Accepts> {
        let answer = self.ask("asset_accepts", &[("harness", harness)]).await?;

        Ok(serde_json::from_str(self.answered(&answer)?)?)
    }

    pub async fn options(&self, harness: &str) -> anyhow::Result<Vec<SessionConfigOption>> {
        let answer = self.ask("asset_options", &[("harness", harness)]).await?;

        Ok(serde_json::from_str(self.answered(&answer)?)?)
    }
}

#[must_use]
pub fn mime(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();

    Some(match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "md" => "text/markdown",
        "html" | "htm" => "text/html",
        "csv" => "text/csv",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "zip" => "application/zip",
        _ => return None,
    })
}
