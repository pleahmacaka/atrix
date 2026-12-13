use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, Entity, FocusHandle, KeyDownEvent, Pixels, Point,
    SharedString, Window, anchored, canvas, deferred, div, px,
};

use crate::motion;

const MARGIN: f32 = 8.;

pub type Close = Rc<dyn Fn(&mut Window, &mut App)>;

type Content = Rc<dyn Fn(&Close, &mut Window, &mut App) -> AnyElement>;

type Place = Rc<dyn Fn(Bounds<Pixels>) -> (Anchor, Point<Pixels>)>;

type Keys = Rc<dyn Fn(&KeyDownEvent, &Close, &mut Window, &mut App) -> bool>;

type Opened = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Default)]
struct State {
    open: Option<(Anchor, Point<Pixels>)>,
    trigger: Rc<Cell<Option<Bounds<Pixels>>>>,
    focus: Option<FocusHandle>,
    restore: Option<FocusHandle>,
}

#[derive(IntoElement)]
pub struct Pop {
    id: SharedString,
    trigger: Button,
    place: Place,
    content: Content,
    keys: Option<Keys>,
    opened: Option<Opened>,
}

impl Pop {
    pub fn new(
        id: impl Into<SharedString>,
        trigger: Button,
        place: impl Fn(Bounds<Pixels>) -> (Anchor, Point<Pixels>) + 'static,
        content: impl Fn(&Close, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            trigger,
            place: Rc::new(place),
            content: Rc::new(content),
            keys: None,
            opened: None,
        }
    }

    pub fn keys(
        mut self,
        keys: impl Fn(&KeyDownEvent, &Close, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        self.keys = Some(Rc::new(keys));
        self
    }

    pub fn opened(mut self, opened: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.opened = Some(Rc::new(opened));
        self
    }
}

pub fn below(trigger: Bounds<Pixels>) -> (Anchor, Point<Pixels>) {
    (
        Anchor::TopRight,
        Point::new(trigger.right(), trigger.bottom() + px(4.)),
    )
}

pub fn above(trigger: Bounds<Pixels>) -> (Anchor, Point<Pixels>) {
    (
        Anchor::BottomLeft,
        Point::new(trigger.left(), trigger.top() - px(4.)),
    )
}

fn open(
    state: &Entity<State>,
    place: &Place,
    opened: Option<&Opened>,
    window: &mut Window,
    cx: &mut App,
) {
    let restore = window.focused(cx);
    let focus = state.update(cx, |state, cx| {
        let trigger = state.trigger.get()?;
        state.open = Some(place(trigger));
        state.restore = restore;
        cx.notify();

        Some(state.focus.get_or_insert_with(|| cx.focus_handle()).clone())
    });
    let Some(focus) = focus else {
        return;
    };
    if let Some(opened) = opened {
        opened(window, cx);
    }
    focus.focus(window, cx);
}

fn close(state: &Entity<State>, window: &mut Window, cx: &mut App) {
    let restore = state.update(cx, |state, cx| {
        state.open = None;
        cx.notify();
        state.restore.take()
    });
    if let Some(restore) = restore {
        restore.focus(window, cx);
    }
}

impl RenderOnce for Pop {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let state = window.use_keyed_state(SharedString::from(format!("{id}/pop")), cx, |_, _| {
            State::default()
        });
        let (shown, measured, focus) = {
            let state = state.read(cx);
            (state.open, state.trigger.clone(), state.focus.clone())
        };
        let live = shown.map(|stored| measured.get().map_or(stored, |bounds| (self.place)(bounds)));
        let phases = motion::presence_by(
            SharedString::from(format!("{id}/shown")),
            live.map(|place| ((), place)),
            window,
            cx,
        );
        let showing = shown.is_some();
        let margin = cx
            .try_global::<crate::SafeArea>()
            .map_or_else(|| window.insets().safe_area, |area| (area.0)())
            .map(|inset| *inset + px(MARGIN));
        let close: Close = {
            let state = state.clone();
            Rc::new(move |window, cx| self::close(&state, window, cx))
        };

        let trigger = self
            .trigger
            .child(
                canvas(
                    move |bounds, window, _| {
                        if measured.replace(Some(bounds)) != Some(bounds) && showing {
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .on_click({
                let state = state.clone();
                let place = self.place.clone();
                let opened = self.opened.clone();
                move |_, window, cx| {
                    if state.read(cx).open.is_some() {
                        self::close(&state, window, cx);
                    } else {
                        open(&state, &place, opened.as_ref(), window, cx);
                    }
                }
            });

        let surfaces: Vec<_> = phases
            .iter()
            .map(|phase| {
                let (anchor, position) = phase.value;
                let body = (self.content)(&close, window, cx);
                let surface = div().occlude().child(body);
                let surface = match (&focus, phase.leaving) {
                    (Some(focus), false) => {
                        let keys = self.keys.clone();
                        let close = close.clone();
                        let outside = state.clone();
                        let dismiss = close.clone();
                        surface
                            .track_focus(focus)
                            .on_key_down(move |event, window, cx| {
                                let handled = keys
                                    .as_ref()
                                    .is_some_and(|keys| keys(event, &close, window, cx));
                                if handled {
                                    cx.stop_propagation();
                                } else if event.keystroke.key == "escape" {
                                    close(window, cx);
                                    cx.stop_propagation();
                                }
                            })
                            .on_mouse_down_out(move |event, window, cx| {
                                let trigger = outside.read(cx).trigger.get();
                                if !trigger.is_some_and(|bounds| bounds.contains(&event.position)) {
                                    dismiss(window, cx);
                                }
                            })
                    }
                    _ => surface,
                };

                deferred(
                    anchored()
                        .anchor(anchor)
                        .position(position)
                        .snap_to_window_with_margin(margin)
                        .child(motion::show(phase, surface)),
                )
                .with_priority(1)
            })
            .collect();

        div().child(trigger).children(surfaces)
    }
}
