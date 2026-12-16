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

const WIDTH: f32 = 240.;
const THUMB: f32 = 12.;
const BAR: f32 = 4.;
const HIT: f32 = 20.;
const DOT: f32 = 3.;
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
            pick: effort.pick,
            dragging: Rc::new(Cell::new(false)),
            default: Rc::new(Cell::new(false)),
        }
    }

    fn pick_at(&mut self, x: f32, default: bool, window: &mut Window, cx: &mut Context<Self>) {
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
        if let Some(stop) = self.stops.get(index) {
            (self.pick)(stop.value.clone(), default, window, cx);
        }
        cx.notify();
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
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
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
        let flag = down_default.get();
        let _ = down_weak.update(cx, |slider, cx| slider.pick_at(x, flag, window, cx));
    });

    let move_weak = weak.clone();
    let move_dragging = dragging.clone();
    let move_default = default.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble || !move_dragging.get() {
            return;
        }
        cx.stop_propagation();
        let x = f32::from(event.position.x - bounds.left());
        let flag = move_default.get();
        let _ = move_weak.update(cx, |slider, cx| slider.pick_at(x, flag, window, cx));
    });

    let up_dragging = dragging.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase != DispatchPhase::Bubble
            || event.button != MouseButton::Left
            || !up_dragging.replace(false)
        {
            return;
        }
        cx.stop_propagation();
    });
}

impl Render for EffortSlider {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let accent = cx.theme().primary.blend(palette.text.opacity(0.35));
        let muted = palette.muted;
        let selected = palette.selected;
        let text = palette.text;
        let count = self.stops.len();
        let last = count.saturating_sub(1);
        let progress = if last == 0 {
            0.
        } else {
            self.current as f32 / last as f32
        };
        let label = self
            .stops
            .get(self.current)
            .map_or("", |stop| stop.label.as_str());
        let label_id = SharedString::from(format!("{}/label", self.id));
        let label = motion::presence(label_id, Some(label.to_owned()), window, cx);
        let label = motion::slot(label, move |label| {
            div()
                .text_sm()
                .text_color(text)
                .child(SharedString::from(label.clone()))
                .into_any_element()
        });
        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(div().text_xs().text_color(muted).child("Effort"))
            .child(label);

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
                    .bg(accent)
                    .with_spring(
                        SharedString::from(format!("{}/thumb", self.id)),
                        motion::spring(progress),
                        move |thumb, phase| thumb.left(px(TRAVEL * phase.clamp(0., 1.))),
                    ),
            )
            .child(surface);

        v_flex()
            .flex_none()
            .w(px(WIDTH))
            .gap_1()
            .py_1()
            .child(header)
            .child(track)
    }
}
