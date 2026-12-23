use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::button::Button;
use gpui_kit::component::{Sizable, Size};
use gpui_kit::{
    App, DispatchPhase, Hsla, IntoElement, Modifiers, MouseMoveEvent, MouseUpEvent, PlatformInput,
    ScrollEvent, ScrollSource, Styled, TouchDragEvent, TouchPhase, Window, canvas, point, px,
};

use crate::style::Palette;

pub(crate) const MOBILE: bool = cfg!(any(target_os = "android", target_os = "ios"));

const TARGET: f32 = 48.;

const CONTROL: f32 = 40.;

const AWAY: f32 = -100_000.;

static PANNING: AtomicBool = AtomicBool::new(false);

pub(crate) fn panning() -> bool {
    PANNING.load(Ordering::Relaxed)
}

pub(crate) trait Touch: Sizable + Styled + Sized {
    fn touch(self) -> Self {
        if MOBILE {
            self.with_size(Size::Medium).size(px(TARGET))
        } else {
            self
        }
    }

    fn press(self) -> Self {
        if MOBILE {
            self.with_size(Size::Medium).h(px(CONTROL))
        } else {
            self
        }
    }

    fn reach(self) -> Self {
        if MOBILE {
            self.with_size(Size::Medium)
                .size(px(CONTROL))
                .my(px(-8.))
                .mr(px(-8.))
        } else {
            self
        }
    }
}

impl Touch for Button {}

pub(crate) fn backdrop(palette: &Palette) -> Hsla {
    if MOBILE {
        palette.panel
    } else {
        palette.window
    }
}

pub(crate) fn release() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |_, _, window, _| {
            window.on_mouse_event(|_: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && window.last_input_was_touch() {
                    lift(window, cx);
                }
            });
            window.on_mouse_event(|event: &ScrollEvent, phase, window, cx| {
                // lifting a finger switches gpui to mouse input, and the fling still scrolls after it
                if phase != DispatchPhase::Capture || event.source != ScrollSource::Touch {
                    return;
                }
                if ended(event.touch_phase) {
                    lift(window, cx);
                } else {
                    PANNING.store(true, Ordering::Relaxed);
                }
            });
            window.on_mouse_event(|event: &TouchDragEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && ended(event.phase) {
                    lift(window, cx);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

fn ended(phase: TouchPhase) -> bool {
    matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled)
}

// gpui keeps the pointer at the last touch point, so whatever lands there next renders hovered
fn lift(window: &mut Window, cx: &mut App) {
    window.defer(cx, |window, cx| {
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: point(px(AWAY), px(AWAY)),
                pressed_button: None,
                modifiers: Modifiers::default(),
            }),
            cx,
        );
        PANNING.store(false, Ordering::Relaxed);
    });
}
