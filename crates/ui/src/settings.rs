use std::collections::BTreeMap;
use std::path::PathBuf;

use agent_client_protocol::v1::schema::SessionConfigOption;
use gpui_kit::component::Colorize;
use gpui_kit::{App, Global, Hsla, Window, WindowBackgroundAppearance};
use serde::{Deserialize, Serialize};

pub const MIN_SCALE: f32 = 0.75;
pub const MAX_SCALE: f32 = 1.5;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub acrylic: bool,
    pub opacity: f32,
    pub motion: bool,
    pub accent: Option<String>,
    pub noise: bool,
    pub grain: f32,
    pub show: Show,
    pub group: Group,
    pub sidebar: f32,
    pub compact: bool,
    pub ui_scale: f32,
    pub text_scale: f32,
    pub onboarded: bool,
    pub options: BTreeMap<String, Vec<SessionConfigOption>>,
    pub defaults: BTreeMap<String, BTreeMap<String, String>>,
    pub auto_update: bool,
    pub background: bool,
    pub atrix_mcp: bool,
    pub skipped: BTreeMap<String, String>,
    pub bot: bool,
    pub bot_harness: String,
    pub knowledge: bool,
    pub tabs: bool,
    pub voice: bool,
    pub share_speech: bool,
    pub speech_device: Option<String>,
    pub microphone: Option<String>,
    pub intro: Option<String>,
    pub voice_instruction: Option<String>,
    pub share_blur: bool,
    pub blur: Blur,
    pub lock_minutes: Option<u32>,
    pub pin: Option<String>,
    pub locked: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            acrylic: cfg!(not(any(target_os = "android", target_os = "ios"))),
            opacity: 0.75,
            motion: true,
            accent: None,
            noise: true,
            grain: 0.3,
            show: Show::All,
            group: Group::Device,
            sidebar: 256.,
            compact: false,
            ui_scale: 1.,
            text_scale: 1.,
            onboarded: false,
            options: BTreeMap::new(),
            defaults: BTreeMap::new(),
            auto_update: true,
            background: true,
            atrix_mcp: true,
            skipped: BTreeMap::new(),
            bot: false,
            bot_harness: "claude-code".to_owned(),
            knowledge: false,
            tabs: false,
            voice: false,
            share_speech: true,
            speech_device: None,
            microphone: None,
            intro: None,
            voice_instruction: None,
            share_blur: true,
            blur: Blur::Everything,
            lock_minutes: None,
            pin: None,
            locked: false,
        }
    }
}

impl Global for Settings {}

impl Settings {
    pub fn load(dir: Option<&PathBuf>) -> Self {
        dir.and_then(|dir| std::fs::read_to_string(dir.join("settings.json")).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: Option<&PathBuf>) {
        let Some(dir) = dir else {
            return;
        };
        let written = std::fs::create_dir_all(dir).and_then(|()| {
            std::fs::write(
                dir.join("settings.json"),
                serde_json::to_string_pretty(self).unwrap_or_default(),
            )
        });
        if let Err(error) = written {
            log::warn!("cannot save settings: {error}");
        }
    }

    pub fn reset(&mut self) {
        let kept = std::mem::take(self);
        *self = Self {
            onboarded: kept.onboarded,
            options: kept.options,
            defaults: kept.defaults,
            skipped: kept.skipped,
            ..Self::default()
        };
    }

    pub fn background(&self) -> WindowBackgroundAppearance {
        if self.acrylic {
            WindowBackgroundAppearance::Blurred
        } else if self.tint().is_some() {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        }
    }

    pub fn tint(&self) -> Option<f32> {
        let opacity = self.opacity.clamp(0.2, 1.);
        let mobile = cfg!(any(target_os = "android", target_os = "ios"));

        (!mobile && (self.acrylic || opacity < 1.)).then_some(opacity)
    }

    pub fn accent(&self) -> Option<Hsla> {
        self.accent
            .as_deref()
            .and_then(|hex| Hsla::parse_hex(hex).ok())
    }

    pub fn grain(&self) -> Option<f32> {
        self.noise.then_some(self.grain.clamp(0., 1.))
    }

    pub fn ui_scale(&self) -> f32 {
        self.ui_scale.clamp(MIN_SCALE, MAX_SCALE)
    }

    pub fn text_scale(&self) -> f32 {
        self.text_scale.clamp(MIN_SCALE, MAX_SCALE)
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    fn persist(cx: &mut App, edit: impl FnOnce(&mut Self)) -> Self {
        let settings = cx.global_mut::<Self>();
        edit(settings);
        let settings = settings.clone();
        settings.save(cx.global::<crate::Profile>().data_dir.as_ref());

        settings
    }

    pub fn store(cx: &mut App, edit: impl FnOnce(&mut Self)) {
        Self::persist(cx, edit);
    }

    pub fn change(window: &mut Window, cx: &mut App, edit: impl FnOnce(&mut Self)) {
        let settings = Self::persist(cx, edit);
        crate::style::apply_theme(&settings, cx);
        cx.set_reduce_motion(!settings.motion);

        let background = settings.background();
        window.set_background_appearance(background);
        for handle in cx.windows() {
            let _ = handle.update(cx, |_, window, _| {
                window.set_background_appearance(background);
            });
        }
        cx.refresh_windows();
    }

    pub fn remember(harness: &str, options: &[SessionConfigOption], cx: &mut App) {
        let known = Self::get(cx).options.get(harness).map(Vec::as_slice) == Some(options);
        if options.is_empty() || known {
            return;
        }

        Self::persist(cx, |settings| {
            settings
                .options
                .insert(harness.to_owned(), options.to_vec());
        });
    }

    pub fn set_default(harness: &str, option: &str, value: &str, cx: &mut App) {
        Self::persist(cx, |settings| {
            settings
                .defaults
                .entry(harness.to_owned())
                .or_default()
                .insert(option.to_owned(), value.to_owned());
        });
    }

    pub fn skip(harness: &str, version: &str, cx: &mut App) {
        Self::persist(cx, |settings| {
            settings
                .skipped
                .insert(harness.to_owned(), version.to_owned());
        });
    }

    pub fn defaults(harness: &str, cx: &App) -> BTreeMap<String, String> {
        Self::get(cx)
            .defaults
            .get(harness)
            .cloned()
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Show {
    #[default]
    All,
    Active,
    Unread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Group {
    #[default]
    Device,
    Folder,
    Harness,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Blur {
    #[default]
    Everything,
    Sidebar,
    Content,
}

impl Blur {
    pub fn sidebar(self) -> bool {
        self != Self::Content
    }

    pub fn content(self) -> bool {
        self != Self::Sidebar
    }
}
