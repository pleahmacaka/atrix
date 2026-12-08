use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, CursorStyle, DispatchPhase, MouseButton, MouseDownEvent, MouseUpEvent, Pixels,
    Point, ScrollEvent, ScrollHandle, WeakEntity, anchored, canvas, deferred, point, px,
};

use crate::style::Palette;

const DEADZONE: f32 = 12.;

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

    pub fn step(&mut self, pointer: Point<Pixels>) -> Pixels {
        let now = Instant::now();
        let elapsed = (now - self.last).as_secs_f32().min(0.05);
        self.last = now;

        let distance = f32::from(pointer.y - self.origin.y);
        let excess = (distance.abs() - DEADZONE).max(0.);
        if self.held && excess > 0. {
            self.dragged = true;
        }

        px(distance.signum() * excess.powf(1.5) * 0.6 * elapsed)
    }

    fn release(&mut self) -> bool {
        self.held = false;
        self.dragged
    }

    pub fn render<V: 'static>(
        &self,
        view: WeakEntity<V>,
        slot: fn(&mut V) -> &mut Option<Autoscroll>,
        palette: &Palette,
    ) -> AnyElement {
        let released = view.clone();
        let stopped = view.clone();
        let wheeled = view;
        let listen = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.set_window_cursor_style(CursorStyle::ResizeUpDown);

                let view = released.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble || event.button != MouseButton::Middle {
                        return;
                    }
                    let _ = view.update(cx, |this, cx| {
                        let state = slot(this);
                        if state.as_mut().is_some_and(Autoscroll::release) {
                            *state = None;
                        }
                        cx.notify();
                    });
                });

                let view = stopped.clone();
                window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    cx.stop_propagation();
                    let _ = view.update(cx, |this, cx| {
                        *slot(this) = None;
                        cx.notify();
                    });
                });

                let view = wheeled.clone();
                window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let _ = view.update(cx, |this, cx| {
                        *slot(this) = None;
                        cx.notify();
                    });
                });
            },
        )
        .absolute()
        .size_0();

        let mark = v_flex()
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
            .child(Icon::new(IconName::ChevronDown).size_3());

        gpui_kit::div()
            .child(listen)
            .child(deferred(
                anchored()
                    .position(self.origin - point(px(14.), px(14.)))
                    .child(mark),
            ))
            .into_any_element()
    }
}

pub fn scroll(handle: &ScrollHandle, delta: Pixels) {
    let offset = handle.offset();
    let max = handle.max_offset();

    handle.set_offset(point(offset.x, (offset.y - delta).clamp(-max.y, px(0.))));
}
