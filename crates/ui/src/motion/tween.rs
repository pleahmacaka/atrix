use std::time::{Duration, Instant};

use gpui_kit::{App, Window};

type Step = Box<dyn FnMut(f32, &mut Window, &mut App) -> bool>;

pub fn tween(
    window: &Window,
    start: Instant,
    duration: Duration,
    reduce: bool,
    step: impl FnMut(f32, &mut Window, &mut App) -> bool + 'static,
) {
    let step: Step = Box::new(step);
    window.on_next_frame(move |window, cx| frame(start, duration, reduce, step, window, cx));
}

fn frame(
    start: Instant,
    duration: Duration,
    reduce: bool,
    mut step: Step,
    window: &mut Window,
    cx: &mut App,
) {
    let t = if reduce || duration.is_zero() {
        1.
    } else {
        (start.elapsed().as_secs_f32() / duration.as_secs_f32()).min(1.)
    };
    let eased = 1. - (1. - t).powi(3);

    if step(eased, window, cx) && t < 1. {
        window.on_next_frame(move |window, cx| frame(start, duration, reduce, step, window, cx));
    }
}
