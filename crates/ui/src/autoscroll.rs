use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, CursorStyle, DispatchPhase, Div, MouseButton, MouseDownEvent, MouseUpEvent,
    Pixels, Point, ScrollEvent, ScrollHandle, WeakEntity, Window, anchored, canvas, deferred,
    point, px,
};

use crate::motion;
use crate::style::Palette;

const DEADZONE: f32 = 12.;

pub type Slot<V> = fn(&mut V) -> &mut Option<Autoscroll>;

pub struct Autoscroll {
    origin: Point<Pixels>,
    held: bool,
    dragged: bool,
    last: Instant,
}

impl Autoscroll {
    pub fn new(origin: Point<Pixels>) -> Self {
        Self {
            origin,
            held: true,
            dragged: false,
            last: Instant::now(),
        }
    }

    pub fn step(&mut self, window: &mut Window) -> Pixels {
        let now = Instant::now();
        let elapsed = (now - self.last).as_secs_f32().min(0.05);
        self.last = now;

        let distance = f32::from(window.mouse_position().y - self.origin.y);
        let excess = (distance.abs() - DEADZONE).max(0.);
        if self.held && excess > 0. {
            self.dragged = true;
        }
        window.request_animation_frame();

        px(distance.signum() * excess.powf(1.5) * 0.6 * elapsed)
    }

    fn release(&mut self) -> bool {
        self.held = false;
        self.dragged
    }
}

pub fn overlay<V: 'static>(
    id: &'static str,
    state: Option<&Autoscroll>,
    view: WeakEntity<V>,
    slot: Slot<V>,
    palette: &Palette,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let marks = motion::presence(id, state.map(|state| state.origin), window, cx);

    state
        .map(|_| listener(view, slot))
        .into_iter()
        .chain(marks.into_iter().map(|mark| {
            deferred(
                anchored()
                    .position(mark.value - point(px(14.), px(14.)))
                    .child(dial(palette).opacity(mark.level)),
            )
            .into_any_element()
        }))
        .collect()
}

fn listener<V: 'static>(view: WeakEntity<V>, slot: Slot<V>) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            window.set_window_cursor_style(CursorStyle::ResizeUpDown);

            let released = view.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble || event.button != MouseButton::Middle {
                    return;
                }
                let _ = released.update(cx, |this, cx| {
                    let state = slot(this);
                    if state.as_mut().is_some_and(Autoscroll::release) {
                        *state = None;
                    }
                    cx.notify();
                });
            });

            let stopped = view.clone();
            window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                cx.stop_propagation();
                let _ = stopped.update(cx, |this, cx| {
                    *slot(this) = None;
                    cx.notify();
                });
            });

            let wheeled = view.clone();
            window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let _ = wheeled.update(cx, |this, cx| {
                    *slot(this) = None;
                    cx.notify();
                });
            });
        },
    )
    .absolute()
    .size_0()
    .into_any_element()
}

fn dial(palette: &Palette) -> Div {
    v_flex()
        .size_7()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(palette.border)
        .bg(palette.raised)
        .shadow_md()
        .text_color(palette.text)
        .child(Icon::new(IconName::ChevronUp).size_3())
        .child(Icon::new(IconName::ChevronDown).size_3())
}

pub fn scroll(handle: &ScrollHandle, delta: Pixels) {
    let offset = handle.offset();
    let max = handle.max_offset();

    handle.set_offset(point(offset.x, (offset.y - delta).clamp(-max.y, px(0.))));
}
