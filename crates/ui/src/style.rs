use std::time::Duration;

use gpui_kit::component::diff::{DiffFile, DiffState};
use gpui_kit::component::{Colorize, Theme, ThemeMode};
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, Hsla, div, hsla, px, rgb, rgba};

use crate::settings::Settings;

pub const FONT: &str = "Pretendard";
pub const CODE_FONT: &str = "JetBrainsMono Nerd Font Mono";

const FONTS: [&[u8]; 6] = [
    include_bytes!("../assets/fonts/Pretendard-Regular.otf"),
    include_bytes!("../assets/fonts/Pretendard-Medium.otf"),
    include_bytes!("../assets/fonts/Pretendard-SemiBold.otf"),
    include_bytes!("../assets/fonts/Pretendard-Bold.otf"),
    include_bytes!("../assets/fonts/JetBrainsMonoNerdFontMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMonoNerdFontMono-Bold.ttf"),
];

const WARM: Duration = Duration::from_millis(300);

const WARMED: Duration = Duration::from_secs(10);

const SAMPLES: [(&str, &str); 4] = [
    ("a.rs", "fn a() -> u8 { 1 } // a\n"),
    ("a.sh", "ls -l \"$a\" | grep a # a\n"),
    ("a.json", "{\"a\": [1, true]}\n"),
    ("a.ts", "const a = (b: string) => `${b}` // a\n"),
];

pub struct Palette {
    pub window: Hsla,
    pub panel: Hsla,
    pub raised: Hsla,
    pub bubble: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub selected: Hsla,
    pub hover: Hsla,
    pub live: Hsla,
    pub unread: Hsla,
    pub danger: Hsla,
}

impl Palette {
    pub fn of(cx: &App) -> Self {
        Self::new(Settings::get(cx).tint())
    }

    pub fn new(tint: Option<f32>) -> Self {
        let alpha = (tint.unwrap_or(1.) + 0.15).min(1.);
        let window: Hsla = rgb(0x0a0a0a).into();
        let panel: Hsla = rgb(0x181818).into();

        Self {
            window: window.opacity(alpha),
            panel: panel.opacity(alpha),
            raised: rgb(0x212121).into(),
            bubble: rgb(0x2a2a2a).into(),
            border: rgb(0x262626).into(),
            text: rgb(0xededed).into(),
            muted: rgb(0x8f8f8f).into(),
            selected: rgba(0xffffff14).into(),
            hover: rgba(0xffffff0d).into(),
            live: rgb(0x4ade80).into(),
            unread: rgb(0x60a5fa).into(),
            danger: rgb(0xf87171).into(),
        }
    }
}

pub fn load_fonts(cx: &App) {
    let fonts = FONTS.into_iter().map(std::borrow::Cow::Borrowed).collect();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        log::warn!("failed to load bundled fonts: {error:#}");
    }
    warm_syntax(cx);
}

fn warm_syntax(cx: &App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(WARM).await;
        let files = SAMPLES.map(|(path, code)| DiffFile::unchanged(path, code));
        let held = cx.update(|cx| {
            cx.new(|cx| {
                let mut state = DiffState::new(files, cx);
                // syntect loads its syntaxes on first use, and only a diff highlights off the UI thread
                state.clear_syntax_highlighter(cx);

                state
            })
        });
        cx.background_executor().timer(WARMED).await;
        drop(held);
    })
    .detach();
}

pub fn apply_theme(settings: &Settings, cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);

    let accent = settings.accent();
    let scale = settings.ui_scale();
    let palette = Palette::new(None);
    let theme = Theme::global_mut(cx);
    theme.font_family = FONT.into();
    theme.mono_font_family = CODE_FONT.into();
    theme.font_size = px(16. * scale);
    theme.mono_font_size = px(13. * scale);
    theme.background = palette.panel;
    theme.foreground = palette.text;
    theme.muted_foreground = palette.muted;
    theme.border = palette.border;
    theme.input = palette.border;
    theme.popover = palette.raised;
    theme.popover_foreground = palette.text;
    theme.tokens.popover = palette.raised.into();
    theme.tokens.background = hsla(0., 0., 0., 0.).into();
    theme.title_bar = hsla(0., 0., 0., 0.);
    theme.title_bar_border = hsla(0., 0., 0., 0.);

    if let Some(accent) = accent {
        let hover = accent.lighten(0.1);
        let active = accent.darken(0.1);
        let foreground: Hsla = if accent.l > 0.6 {
            rgb(0x0a0a0a).into()
        } else {
            rgb(0xffffff).into()
        };
        theme.primary = accent;
        theme.primary_hover = hover;
        theme.primary_active = active;
        theme.primary_foreground = foreground;
        theme.button_primary = accent;
        theme.button_primary_hover = hover;
        theme.button_primary_active = active;
        theme.button_primary_foreground = foreground;
        theme.ring = accent;
        theme.tokens.primary = accent.into();
        theme.tokens.primary_hover = hover.into();
        theme.tokens.primary_active = active.into();
        theme.tokens.primary_foreground = foreground.into();
        theme.tokens.button_primary = accent.into();
        theme.tokens.button_primary_hover = hover.into();
        theme.tokens.button_primary_active = active.into();
        theme.tokens.button_primary_foreground = foreground.into();
        theme.tokens.ring = accent.into();
    }
}

pub fn card(palette: &Palette) -> Div {
    div()
        .px_3p5()
        .rounded_lg()
        .border_1()
        .border_color(palette.selected)
        .bg(palette.hover)
}
