use std::borrow::Cow;

use gpui_kit::assets::AllAssets;
use gpui_kit::{AssetSource, SharedString};

macro_rules! logos {
    ($($id:literal),* $(,)?) => {
        const LOGOS: &[(&str, &str, &[u8])] = &[$((
            $id,
            concat!("harness/", $id, ".svg"),
            include_bytes!(concat!("../assets/harness/", $id, ".svg")),
        )),*];
    };
}

logos!(
    "aider",
    "amp",
    "antigravity",
    "auggie",
    "autohand",
    "bob",
    "claude-code",
    "cline",
    "codex",
    "cohere",
    "copilot",
    "cortex",
    "crow-cli",
    "crush",
    "cursor",
    "deepagents",
    "devin",
    "dimcode",
    "dirac",
    "droid",
    "fast-agent",
    "gemini",
    "glm",
    "goose",
    "grok",
    "junie",
    "kilo",
    "kimchi",
    "kimi",
    "kiro",
    "letta",
    "minimax",
    "muse",
    "nova",
    "omp",
    "opencode",
    "openhands",
    "pi",
    "poolside",
    "qoder",
    "qwen",
    "stakpak",
    "vibe",
    "vtcode",
);

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        match LOGOS.iter().find(|(_, served, _)| *served == path) {
            Some((_, _, bytes)) => Ok(Some(Cow::Borrowed(bytes))),
            None => AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        AllAssets.list(path)
    }
}

pub fn logo(harness: &str) -> Option<&'static str> {
    let harness = atrix_client::split(harness).0;
    LOGOS
        .iter()
        .find(|(id, _, _)| *id == harness)
        .map(|(_, served, _)| *served)
}
