use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use atrix_client::{ConfigFile, ConfigFormat, ConfigSave, FAILED};
use futures_util::StreamExt;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

pub async fn list(harness: String) -> anyhow::Result<String> {
    let detected = match detected(&harness).await {
        Ok(detected) => detected,
        Err(error) => return Ok(format!("{FAILED}{error}")),
    };
    let files = tokio::task::spawn_blocking(move || read(&detected)).await?;

    Ok(serde_json::to_string(&files)?)
}

pub async fn save<S>(
    ws: &mut WebSocketStream<S>,
    harness: String,
    path: String,
) -> anyhow::Result<String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let sent: ConfigSave = loop {
        match ws.next().await {
            Some(Ok(Message::Text(text))) => break serde_json::from_str(&text)?,
            Some(Ok(_)) => {}
            Some(Err(error)) => return Err(error.into()),
            None => anyhow::bail!("the editor left before sending the file"),
        }
    };
    let saved = match detected(&harness).await {
        Ok(detected) => {
            tokio::task::spawn_blocking(move || store(&detected, &harness, &path, &sent)).await?
        }
        Err(error) => Err(error),
    };

    Ok(match saved {
        Ok(()) => "ok".to_owned(),
        Err(error) => format!("{FAILED}{error}"),
    })
}

fn read(detected: &tackroom::Detected) -> Vec<ConfigFile> {
    detected
        .config_files()
        .into_iter()
        .map(|file| ConfigFile {
            content: file
                .exists
                .then(|| fs::read_to_string(&file.path).ok())
                .flatten(),
            path: file.path.to_string_lossy().into_owned(),
            format: format(file.format),
        })
        .collect()
}

fn store(
    detected: &tackroom::Detected,
    harness: &str,
    path: &str,
    sent: &ConfigSave,
) -> anyhow::Result<()> {
    let file = detected
        .config_files()
        .into_iter()
        .find(|file| file.path == Path::new(path))
        .with_context(|| format!("{path} is not a {harness} settings file. Reopen the page."))?;
    let current = match fs::read_to_string(&file.path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => anyhow::bail!("Cannot read {path}: {error}. Check the file permissions."),
    };
    anyhow::ensure!(
        current == sent.base,
        "{path} changed outside Atrix. Reopen the page to load it."
    );

    write(&file.path, format(file.format), &sent.content)
}

async fn detected(harness: &str) -> anyhow::Result<tackroom::Detected> {
    let found = crate::agents::find(harness).await;
    if tackroom::split(harness).1.is_some() {
        return found;
    }
    tackroom::harness(harness).with_context(|| format!("{harness} is unknown. Update Atrix."))?;

    found.with_context(|| format!("{harness} is not installed. Install it first."))
}

fn format(format: tackroom::ConfigFormat) -> ConfigFormat {
    match format {
        tackroom::ConfigFormat::Json => ConfigFormat::Json,
        tackroom::ConfigFormat::Jsonc => ConfigFormat::Jsonc,
        tackroom::ConfigFormat::Toml => ConfigFormat::Toml,
    }
}

fn write(path: &Path, format: ConfigFormat, content: &str) -> anyhow::Result<()> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .context("The settings path has no file name. Reopen the page.")?;
    check(&name, format, content)?;

    let sibling = |suffix: &str| -> PathBuf { path.with_file_name(format!("{name}{suffix}")) };
    let backup = sibling(".atrix-backup");
    let temp = sibling(".atrix-tmp");
    let failed = |error: std::io::Error| {
        anyhow::anyhow!("Cannot write {name}: {error}. Check the folder permissions.")
    };

    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(failed)?;
    }
    if path.is_file() && !backup.exists() {
        fs::copy(path, &backup).map_err(failed)?;
    }
    fs::write(&temp, content).map_err(failed)?;
    fs::rename(&temp, path).map_err(failed)
}

fn check(name: &str, format: ConfigFormat, content: &str) -> anyhow::Result<()> {
    let fix = "Fix it and save again.";

    match format {
        ConfigFormat::Json => serde_json::from_str::<serde_json::Value>(content)
            .map(drop)
            .map_err(|error| {
                anyhow::anyhow!(
                    "{name} is not valid JSON at line {}, column {}. {fix}",
                    error.line(),
                    error.column()
                )
            }),
        ConfigFormat::Jsonc => jsonc_parser::parse_to_value(content, &Default::default())
            .map(drop)
            .map_err(|error| {
                anyhow::anyhow!(
                    "{name} is not valid JSON at line {}, column {}. {fix}",
                    error.line_display(),
                    error.column_display()
                )
            }),
        ConfigFormat::Toml => {
            content
                .parse::<toml_edit::DocumentMut>()
                .map(drop)
                .map_err(|error| {
                    let before = error.span().and_then(|span| content.get(..span.start));
                    let line = before.map_or(0, |text| text.matches('\n').count()) + 1;
                    anyhow::anyhow!("{name} is not valid TOML at line {line}. {fix}")
                })
        }
    }
}
