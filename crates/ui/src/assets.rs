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

pub const LEFT: &str = "mark/left.svg";

pub const RIGHT: &str = "mark/right.svg";

const SHAPES: [(&str, &[u8]); 2] = [
    (LEFT, include_bytes!("../assets/mark/left.svg")),
    (RIGHT, include_bytes!("../assets/mark/right.svg")),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let shape = SHAPES
            .iter()
            .find(|(served, _)| *served == path)
            .map(|(_, bytes)| *bytes);
        let logo = LOGOS
            .iter()
            .find(|(_, served, _)| *served == path)
            .map(|(_, _, bytes)| *bytes);

        match shape.or(logo) {
            Some(bytes) => Ok(Some(Cow::Borrowed(bytes))),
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
