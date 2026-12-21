use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{Sizable, Size, StyledExt, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, App, Corners, Div, Entity, SharedString, SpringAnimationElement, Window, div, px,
};

use crate::motion;
use crate::style::Palette;

const ROWS: usize = 8;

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
        .py_1()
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

pub fn grown(
    id: &'static str,
    input: &Entity<TextareaState>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let (len, newline, rows) = {
        let state = input.read(cx);
        let text = state.value();
        (
            text.len(),
            text.contains('\n'),
            state.display_map().wrap_row_count(),
        )
    };
    let held = window.use_keyed_state(SharedString::from(format!("{id}-grown")), cx, |_, _| {
        None::<usize>
    });
    let next = match *held.read(cx) {
        _ if len == 0 => None,
        None if newline || rows > 1 => Some(len),
        Some(at) if !newline && rows <= 1 && len < at => None,
        kept => kept,
    };
    held.update(cx, |held, _| *held = next);

    next.is_some()
}

pub fn grow(
    id: &'static str,
    input: &Entity<TextareaState>,
    textarea: Textarea,
    window: &Window,
    cx: &App,
) -> Div {
    let state = input.read(cx);
    let line = state
        .line_height()
        .filter(|line| *line > px(0.))
        .unwrap_or(window.rem_size() * 1.25);
    let rows = state.display_map().wrap_row_count().clamp(1, ROWS);
    let height = line * rows as f32 + Size::Small.input_py() * 2.;

    let clip = div()
        .w_full()
        .overflow_hidden()
        .child(textarea.small().h(height))
        .with_spring(
            SharedString::from(format!("{id}-grow")),
            motion::spring(height),
            |clip, height| clip.h(height),
        );

    div().w_full().child(clip)
}
