use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::{StyledExt, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnimationExt, App, Corners, Div, SharedString, SpringAnimationElement, div, px};

use crate::motion;
use crate::style::Palette;

fn radius(level: f32) -> f32 {
    let t = level.clamp(0., 1.);

    9999. + (24. - 9999.) * t
}

pub fn pill(
    id: &'static str,
    focused: bool,
    expanded: bool,
    palette: &Palette,
) -> SpringAnimationElement<Div> {
    let border = palette.border;
    let rim = palette.muted;
    let shape = SharedString::from(format!("{id}-shape"));
    let focus = SharedString::from(format!("{id}-focus"));
    let edge = SharedString::from(format!("{id}-edge"));
    let shell = v_flex()
        .relative()
        .w_full()
        .gap_1p5()
        .px_2()
        .py_1p5()
        .border_1()
        .border_color(border)
        .bg(palette.raised)
        .shadow_md()
        .with_spring(shape, motion::spring(expanded), move |pill, phase| {
            pill.corner_radii(Corners::all(px(radius(phase.0))))
        });
    let overlay = div()
        .absolute()
        .inset_0()
        .with_spring(focus, motion::spring(focused), |ring, phase| {
            ring.opacity(0.6 * phase.0.clamp(0., 1.))
        })
        .child(
            div()
                .absolute()
                .inset_0()
                .border_1()
                .border_color(rim)
                .with_spring(edge, motion::spring(expanded), |rim, phase| {
                    rim.corner_radii(Corners::all(px(radius(phase.0))))
                }),
        );

    shell.child(overlay)
}

pub fn round_button(id: &'static str, palette: &Palette, cx: &App) -> Button {
    Button::new(id)
        .custom(
            ButtonCustomVariant::new(cx)
                .color(palette.text)
                .foreground(palette.window)
                .hover(palette.text.opacity(0.85))
                .active(palette.text.opacity(0.75)),
        )
        .rounded_full()
}
