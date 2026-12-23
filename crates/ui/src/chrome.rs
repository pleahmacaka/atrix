use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Div, EntityId, Global, Hsla, Pixels, Window, WindowControlArea, div, px,
};

use crate::motion;
use crate::style::Palette;

pub const ROW: f32 = 36.;

pub const LIP: f32 = 6.;

pub const INSET: f32 = 160.;

const CONTROL: f32 = 36.;

#[derive(Clone, Copy, Default)]
pub struct Corner {
    pub inset: Pixels,
    pub pane: Option<EntityId>,
}

impl Global for Corner {}

pub fn corner(cx: &App) -> Corner {
    cx.try_global::<Corner>().copied().unwrap_or_default()
}

pub fn merged(cx: &App) -> bool {
    corner(cx).inset > px(0.)
}

pub fn drag<E: InteractiveElement>(element: E) -> E {
    element.window_control_area(WindowControlArea::Drag)
}

// gpui drops the drag area of a reused `.cached()` view, so the strip lies behind the page instead
pub fn strip() -> Div {
    drag(div().absolute().top_0().left_0().right_0().h(px(LIP + ROW)))
}

pub fn controls(window: &mut Window, cx: &mut App) -> AnyElement {
    let palette = Palette::of(cx);
    let danger: Hsla = gpui_kit::rgb(0xc42b1c).into();
    let white: Hsla = gpui_kit::rgb(0xffffff).into();
    let muted = palette.muted;
    let maximize = if window.is_maximized() {
        IconName::WindowRestore
    } else {
        IconName::WindowMaximize
    };
    let buttons = [
        (
            "window-min",
            IconName::WindowMinimize,
            WindowControlArea::Min,
            palette.hover,
            palette.text,
        ),
        (
            "window-max",
            maximize,
            WindowControlArea::Max,
            palette.hover,
            palette.text,
        ),
        (
            "window-close",
            IconName::WindowClose,
            WindowControlArea::Close,
            danger,
            white,
        ),
    ];

    h_flex()
        .h_full()
        .gap_0p5()
        .children(buttons.map(|(id, icon, area, hover, lit)| {
            let button = div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .w(px(CONTROL))
                .h(px(ROW - 6.))
                .rounded_md()
                .occlude()
                .window_control_area(area)
                .child(Icon::new(icon).size_4());

            motion::hovered(id, button, window, cx, move |button, level| {
                button
                    .bg(hover.opacity(level))
                    .text_color(motion::mix(muted, lit, level))
            })
        }))
        .into_any_element()
}
