use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{
    DispatchPhase, IntoElement, Pixels, ScrollDelta, ScrollEvent, Styled, Window, canvas, px,
};

const EASE: f32 = 0.22;

#[derive(Clone, Default)]
pub struct Smooth(Rc<Cell<f32>>);

impl Smooth {
    pub fn catcher(&self) -> impl IntoElement {
        let pending = self.0.clone();

        canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                let pending = pending.clone();
                window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                    let ScrollDelta::Lines(lines) = event.delta else {
                        return;
                    };
                    if phase != DispatchPhase::Capture
                        || !bounds.contains(&event.position)
                        || lines.y == 0.
                    {
                        return;
                    }
                    let line = f32::from(window.line_height());
                    pending.set(pending.get() - lines.y * line);
                    cx.stop_propagation();
                    window.refresh();
                });
            },
        )
        .absolute()
        .size_full()
    }

    pub fn step(&self, window: &mut Window) -> Option<Pixels> {
        let pending = self.0.get();
        if pending.abs() < 0.5 {
            self.0.set(0.);
            return None;
        }

        let step = if pending.abs() < 2. {
            pending
        } else {
            pending * EASE
        };
        self.0.set(pending - step);
        window.request_animation_frame();

        Some(px(step))
    }
}
