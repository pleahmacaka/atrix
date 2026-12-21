use gpui_kit::component::{StyledExt, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, Window, div, px, rgb, svg};

use crate::style::Palette;
use crate::{assets, motion};

const WIDE: f32 = 38. / 40.;

const BASELINE: f32 = 0.816;

const WORD: &str = "ATRIX";

const TRACKING: f32 = 0.12;

const TONES: [(&str, u32); 2] = [(assets::LEFT, 0x9e6add), (assets::RIGHT, 0xbaa3db)];

fn shape(size: f32) -> Div {
    div()
        .relative()
        .flex_none()
        .w(px(size * WIDE))
        .h(px(size))
        .children(TONES.map(|(path, tone)| {
            svg()
                .path(path)
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .text_color(rgb(tone))
        }))
}

fn arrive(element: Div, cx: &App) -> AnyElement {
    if cx.reduce_motion() {
        element.into_any_element()
    } else {
        motion::rise(element, "compose-mark").into_any_element()
    }
}

#[derive(IntoElement)]
pub struct Logo {
    size: f32,
}

impl Logo {
    pub fn new(size: f32) -> Self {
        Self { size }
    }
}

impl RenderOnce for Logo {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        arrive(shape(self.size), cx)
    }
}

#[derive(IntoElement)]
pub struct Lockup {
    size: f32,
}

impl Lockup {
    pub fn new(size: f32) -> Self {
        Self { size }
    }
}

impl RenderOnce for Lockup {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let size = self.size;
        let font = size * 0.9;
        let word = h_flex()
            .gap(px(font * TRACKING))
            .text_size(px(font))
            .line_height(px(size))
            .font_semibold()
            .text_color(Palette::of(cx).text)
            .children(
                WORD.char_indices()
                    .map(|(ix, _)| div().child(&WORD[ix..ix + 1])),
            );
        let lockup = h_flex()
            .flex_none()
            .items_end()
            .gap(px(size * 0.28))
            .child(shape(size * 0.84).mb(px(size * (1. - BASELINE))))
            .child(word);

        arrive(lockup, cx)
    }
}
