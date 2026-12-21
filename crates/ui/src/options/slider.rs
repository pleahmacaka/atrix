use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, App, Bounds, Context, DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Render, SharedString, WeakEntity, Window, canvas, div, px,
};

use crate::motion;
use crate::style::Palette;

pub const WIDTH: f32 = 256.;
const THUMB: f32 = 16.;
const BAR: f32 = 6.;
const HIT: f32 = 24.;
const DOT: f32 = 4.;
const INSET: f32 = THUMB / 2.;
const TRAVEL: f32 = WIDTH - THUMB;

pub type Pick = Rc<dyn Fn(String, bool, &mut Window, &mut App)>;

#[derive(Clone)]
pub struct Stop {
    pub value: String,
    pub label: String,
}

#[derive(Clone)]
pub struct Effort {
    pub id: SharedString,
    pub stops: Vec<Stop>,
    pub current: usize,
    pub pick: Pick,
}

pub struct EffortSlider {
    id: SharedString,
    stops: Vec<Stop>,
    current: usize,
    committed: usize,
    pick: Pick,
    dragging: Rc<Cell<bool>>,
    default: Rc<Cell<bool>>,
}

impl EffortSlider {
    pub fn new(effort: Effort) -> Self {
        let current = effort.current.min(effort.stops.len().saturating_sub(1));

        Self {
            id: effort.id,
            stops: effort.stops,
            current,
            committed: current,
            pick: effort.pick,
            dragging: Rc::new(Cell::new(false)),
            default: Rc::new(Cell::new(false)),
        }
    }

    fn slide_to(&mut self, x: f32, cx: &mut Context<Self>) {
        let Some(last) = self.stops.len().checked_sub(1) else {
            return;
        };
        let progress = if last == 0 {
            0.
        } else {
            ((x - INSET) / TRAVEL).clamp(0., 1.)
        };
        let index = (progress * last as f32).round() as usize;
        if index == self.current {
            return;
        }
        self.current = index;
        cx.notify();
    }

    fn release(&mut self, default: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.current == self.committed && !default {
            return;
        }
        self.committed = self.current;
        if let Some(stop) = self.stops.get(self.current) {
            (self.pick)(stop.value.clone(), default, window, cx);
        }
    }
}

fn listeners(
    weak: WeakEntity<EffortSlider>,
    dragging: &Rc<Cell<bool>>,
    default: &Rc<Cell<bool>>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let down_weak = weak.clone();
    let down_dragging = dragging.clone();
    let down_default = default.clone();
    window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
        if phase != DispatchPhase::Bubble
            || event.button != MouseButton::Left
            || !bounds.contains(&event.position)
        {
            return;
        }
        cx.stop_propagation();
        down_dragging.set(true);
        down_default.set(event.modifiers.control);
        let x = f32::from(event.position.x - bounds.left());
        let _ = down_weak.update(cx, |slider, cx| slider.slide_to(x, cx));
    });

    let move_weak = weak.clone();
    let move_dragging = dragging.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase != DispatchPhase::Bubble || !move_dragging.get() {
            return;
        }
        cx.stop_propagation();
        let x = f32::from(event.position.x - bounds.left());
        let _ = move_weak.update(cx, |slider, cx| slider.slide_to(x, cx));
    });

    let up_dragging = dragging.clone();
    let up_default = default.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble
            || event.button != MouseButton::Left
            || !up_dragging.replace(false)
        {
            return;
        }
        cx.stop_propagation();
        let flag = up_default.replace(false);
        let _ = weak.update(cx, |slider, cx| slider.release(flag, window, cx));
    });
}

impl Render for EffortSlider {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let accent = cx.theme().primary.blend(palette.text.opacity(0.35));
        let muted = palette.muted;
        let selected = palette.selected;
        let count = self.stops.len();
        let last = count.saturating_sub(1);
        let progress = if last == 0 {
            0.
        } else {
            self.current as f32 / last as f32
        };

        let marks = (0..count).map(move |index| {
            let t = if last == 0 {
                0.
            } else {
                index as f32 / last as f32
            };
            let center = INSET + t * TRAVEL;

            div()
                .absolute()
                .top(px((HIT - DOT) / 2.))
                .left(px(center - DOT / 2.))
                .size(px(DOT))
                .rounded_full()
                .bg(muted.opacity(0.55))
        });

        let weak = cx.entity().downgrade();
        let dragging = self.dragging.clone();
        let default = self.default.clone();
        let surface = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                listeners(weak, &dragging, &default, bounds, window);
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let track = div()
            .relative()
            .flex_none()
            .w(px(WIDTH))
            .h(px(HIT))
            .cursor_pointer()
            .child(
                div()
                    .absolute()
                    .left(px(INSET))
                    .top(px((HIT - BAR) / 2.))
                    .w(px(TRAVEL))
                    .h(px(BAR))
                    .rounded_full()
                    .bg(selected),
            )
            .children(marks)
            .child(
                div()
                    .absolute()
                    .left(px(INSET))
                    .top(px((HIT - BAR) / 2.))
                    .h(px(BAR))
                    .rounded_full()
                    .bg(accent)
                    .with_spring(
                        SharedString::from(format!("{}/fill", self.id)),
                        motion::spring(progress),
                        move |fill, phase| fill.w(px(TRAVEL * phase.clamp(0., 1.))),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .top(px((HIT - THUMB) / 2.))
                    .size(px(THUMB))
                    .rounded_full()
                    .bg(palette.text)
                    .border_2()
                    .border_color(accent)
                    .shadow_md()
                    .with_spring(
                        SharedString::from(format!("{}/thumb", self.id)),
                        motion::spring(progress),
                        move |thumb, phase| thumb.left(px(TRAVEL * phase.clamp(0., 1.))),
                    ),
            )
            .child(surface);

        let current = self.current;
        let labels = h_flex().w(px(WIDTH)).justify_between().text_xs().children(
            self.stops.iter().enumerate().map(|(index, stop)| {
                div()
                    .child(SharedString::from(stop.label.clone()))
                    .with_spring(
                        SharedString::from(format!("{}/stop/{index}", self.id)),
                        motion::spring(index == current),
                        move |label, phase| {
                            label.text_color(motion::mix(muted, accent, phase.0.clamp(0., 1.)))
                        },
                    )
            }),
        );

        v_flex()
            .flex_none()
            .w(px(WIDTH))
            .gap_1()
            .py_1()
            .child(track)
            .child(labels)
    }
}
