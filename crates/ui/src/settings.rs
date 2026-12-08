use std::path::PathBuf;

use gpui_kit::component::Colorize;
use gpui_kit::{App, Global, Hsla, WindowBackgroundAppearance};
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
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            acrylic: cfg!(not(any(target_os = "android", target_os = "ios"))),
            opacity: 0.2,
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
