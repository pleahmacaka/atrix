use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PlatformInput, Window, canvas,
};

// Windows swallows the button-up that ends a title-bar click or move, so a buttonless move stands in for it
pub(super) fn guard(window: &mut Window, cx: &mut App) -> AnyElement {
    let held = window
        .use_keyed_state("mouse-held", cx, |_, _| Rc::new(Cell::new(false)))
        .read(cx)
        .clone();

    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let pressed = held.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, _, _| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                    pressed.set(true);
                }
            });

            let released = held.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, _| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                    released.set(false);
                }
            });

            let stuck = held.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture
                    || event.pressed_button.is_some()
                    || !stuck.replace(false)
                {
                    return;
                }
                cx.stop_propagation();
                let moved = event.clone();
                window.defer(cx, move |window, cx| {
                    let release = MouseUpEvent {
                        button: MouseButton::Left,
                        position: moved.position,
                        modifiers: moved.modifiers,
                        click_count: 1,
                    };
                    window.dispatch_event(PlatformInput::MouseUp(release), cx);
                    window.dispatch_event(PlatformInput::MouseMove(moved), cx);
                });
            });
        },
    )
    .absolute()
    .size_0()
    .into_any_element()
}
