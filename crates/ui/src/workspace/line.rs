use gpui_kit::component::StyledExt;
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, Pixels, Rems, SharedString, div, px, rems};

use super::MOBILE;
use crate::settings::Settings;
use crate::style::Palette;

const EDGE: f32 = 0.5;

const GLYPH: f32 = 1.;

const GAP: f32 = if MOBILE { 0.75 } else { 0.5 };

const STEP: f32 = 0.875;

pub(crate) const SLOT: f32 = 1.25;

pub(crate) fn compact(cx: &App) -> bool {
    Settings::get(cx).compact && !MOBILE
}

pub(crate) fn height(cx: &App) -> Rems {
    match (MOBILE, compact(cx)) {
        (true, _) => rems(3.),
        (_, true) => rems(1.75),
        _ => rems(2.),
    }
}

pub(crate) fn margin(cx: &App) -> Pixels {
    if compact(cx) { px(1.) } else { px(2.) }
}

pub(crate) fn columns<E: Styled>(row: E) -> E {
    nested(row, 0)
}

pub(crate) fn nested<E: Styled>(row: E, depth: usize) -> E {
    row.pl(rems(EDGE + STEP * depth as f32))
        .pr(rems(EDGE))
        .gap(rems(GAP))
}

pub(crate) fn inset<E: Styled>(row: E) -> E {
    row.px(rems(EDGE + (SLOT - GLYPH) / 2.))
}

pub(crate) fn icon(glyph: impl IntoElement) -> Div {
    div()
        .flex_none()
        .relative()
        .w(rems(SLOT))
        .flex()
        .items_center()
        .justify_center()
        .child(glyph)
}

pub(crate) fn heading(text: impl Into<SharedString>, palette: &Palette) -> Div {
    inset(div())
        .min_w_0()
        .truncate()
        .text_xs()
        .font_medium()
        .text_color(palette.muted)
        .child(text.into())
}
