use atrix_client::Remote;
use atrix_client::speech::Load;
use atrix_ui::voice::route;
use base64::Engine;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::schemars::{self, JsonSchema};
use rmcp::{tool, tool_router};
use serde::Deserialize;

use super::{Atrix, fail, json};

const MIB: u64 = 1 << 20;

#[derive(Deserialize, JsonSchema)]
struct TranscribeArgs {
    #[schemars(
        description = "Absolute path of an audio file on this machine: wav, mp3, flac, ogg, m4a or aac."
    )]
    path: Option<String>,
    #[schemars(description = "The audio file's bytes in base64, instead of path.")]
    audio: Option<String>,
    #[schemars(description = "Language code, like en or ko. Defaults to the device's language.")]
    language: Option<String>,
    #[schemars(
        description = "Device id or name from list_stt_devices. Omit to let Atrix pick the least busy device."
    )]
    device: Option<String>,
}

#[tool_router(router = speech_router, vis = "pub(super)")]
impl Atrix {
    #[tool(
        description = "List paired devices that can transcribe speech, with CPU use, free memory, queued jobs and whether the model is loaded. `automatic` names the device transcribe picks when no device is given."
    )]
    async fn list_stt_devices(&self) -> Result<String, String> {
        let remotes = self.remotes().await?;
        let loads = route::probe(remotes.clone()).await;
        let automatic = route::choose(None, &loads).map(|remote| remote.name.clone());
        let devices: Vec<_> = remotes
            .iter()
            .map(|remote| {
                let load = loads
                    .iter()
                    .find(|(known, _)| known.id == remote.id)
                    .map(|(_, load)| load);
                describe(remote, load)
            })
            .collect();

        json(&serde_json::json!({
            "automatic": automatic,
            "devices": devices,
        }))
    }

    #[tool(
        description = "Transcribe an audio file to text on a paired device. Returns the text, language, audio seconds, seconds taken and the device that ran it."
    )]
    async fn transcribe(
        &self,
        Parameters(args): Parameters<TranscribeArgs>,
    ) -> Result<String, String> {
        let audio = match (args.path, args.audio) {
            (Some(path), _) => tokio::fs::read(&path)
                .await
                .map_err(|error| format!("Cannot read {path} ({error}); check the path."))?,
            (None, Some(audio)) => base64::engine::general_purpose::STANDARD
                .decode(audio.trim())
                .map_err(|error| {
                    format!("The audio is not valid base64 ({error}); encode it again.")
                })?,
            (None, None) => return Err("No audio was given; pass path or audio.".to_owned()),
        };

        let loads = route::probe(self.remotes().await?).await;
        let wanted = match args.device.as_deref() {
            Some(device) => Some(self.device(Some(device)).await?.id.to_string()),
            None => None,
        };
        let remote = route::choose(wanted.as_deref(), &loads).ok_or_else(|| {
            "No reachable device can transcribe; call list_stt_devices and install a voice model."
                .to_owned()
        })?;
        let heard = remote
            .transcribe(&audio, None, args.language.as_deref())
            .await
            .map_err(fail("check the device with list_stt_devices and retry"))?;

        json(&serde_json::json!({
            "text": heard.text,
            "language": heard.language,
            "seconds": heard.duration,
            "took_seconds": heard.took,
            "device": remote.name,
            "device_id": remote.id.to_string(),
        }))
    }
}

impl Atrix {
    pub(super) async fn can_transcribe(&self) -> bool {
        let Ok(remotes) = self.remotes().await else {
            return false;
        };

        route::probe(remotes)
            .await
            .iter()
            .any(|(_, load)| load.allowed)
    }
}

fn describe(remote: &Remote, load: Option<&Load>) -> serde_json::Value {
    let mut described = serde_json::json!({
        "id": remote.id.to_string(),
        "name": remote.name,
        "this": remote.local.is_some(),
        "online": load.is_some(),
    });
    if let Some(load) = load {
        described["can_transcribe"] = load.allowed.into();
        described["model_installed"] = load.installed.into();
        described["sharing"] = load.shared.into();
        described["model_loaded"] = load.loaded.into();
        described["queue"] = load.queue.into();
        described["cpu_percent"] = ((load.cpu * 100.).round() as u32).into();
        described["free_memory_mb"] = (load.free / MIB).into();
        described["score"] = route::score(load, remote.local.is_some()).into();
    }

    described
}
