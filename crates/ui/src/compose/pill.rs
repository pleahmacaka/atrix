use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{Disableable, Sizable, Size, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, App, Div, ElementId, Entity, Pixels, Rems, SharedString, SpringAnimationElement,
    Window, div, px, rems,
};

use crate::motion;
use crate::style::Palette;

const ROWS: usize = 8;

const HALF_HEIGHT: f32 = 1.3125;

const ROUNDED: f32 = 1.5;

const TEXT: f32 = 0.875;

const SLACK: Pixels = px(12.);

const LONG: usize = 1024;

fn radius(level: f32) -> Rems {
    rems(HALF_HEIGHT + (ROUNDED - HALF_HEIGHT) * level.clamp(0., 1.))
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
            pill.rounded(radius(phase.0))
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
                    rim.rounded(radius(phase.0))
                }),
        );

    shell.child(overlay)
}

pub fn round_button(id: &'static str, enabled: bool, palette: &Palette, cx: &App) -> Button {
    Button::new(id)
        .custom(
            ButtonCustomVariant::new(cx)
                .color(palette.text)
                .foreground(palette.window)
                .hover(palette.text.opacity(0.85))
                .active(palette.text.opacity(0.75)),
        )
        .rounded_full()
        .disabled(!enabled)
        // the custom variant paints its colour at 20%, so a live button looks disabled
        .when(enabled, |button| button.bg(palette.text).cursor_pointer())
}

pub fn working(
    id: impl Into<ElementId>,
    face: impl IntoElement,
    busy: bool,
    size: Size,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let muted = Palette::of(cx).muted;
    let turning = motion::presence(id, busy.then_some(()), window, cx);
    let level = turning.first().map_or(0., |phase| phase.level);

    div()
        .relative()
        .child(div().opacity(1. - level).child(face))
        .children(turning.first().map(|phase| {
            motion::show(phase, motion::spinner(size, muted, window))
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
        }))
}

#[derive(Clone, Copy, Default)]
struct Line {
    grown: bool,
    width: Pixels,
    screen: Pixels,
}

fn overflows(text: &SharedString, width: Pixels, window: &Window) -> bool {
    if text.contains('\n') || text.len() > LONG {
        return true;
    }
    if text.is_empty() || width <= px(0.) {
        return false;
    }

    let run = window.text_style().to_run(text.len());
    let size = window.rem_size() * TEXT;
    let line = window
        .text_system()
        .shape_line(text.clone(), size, &[run], None);

    line.width + SLACK > width
}

pub fn grown(
    id: &'static str,
    input: &Entity<TextareaState>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let (text, width) = {
        let state = input.read(cx);
        (state.value(), state.input_bounds().size.width)
    };
    let screen = window.viewport_size().width;
    let held = window.use_keyed_state(SharedString::from(format!("{id}-grown")), cx, |_, _| {
        Line::default()
    });
    let mut line = *held.read(cx);
    if !line.grown && width > px(0.) {
        line.width = if line.screen == screen {
            line.width.min(width)
        } else {
            width
        };
        line.screen = screen;
    }
    line.grown = overflows(&text, line.width, window);
    held.update(cx, |held, _| *held = line);

    line.grown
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
