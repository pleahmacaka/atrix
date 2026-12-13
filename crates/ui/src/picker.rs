use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme, ThemeStyled, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, Entity, KeyDownEvent, Pixels, Point, SharedString, Window,
    div, px,
};

use crate::pop::{Close, Pop};
use crate::style::Palette;
use crate::{motion, smooth};

const ROW: f32 = 32.;

const SHOWN: usize = 5;

const PAD: f32 = 4.;

const INSET: f32 = 1.;

const INDENT: f32 = 12.;

pub type Pick = Rc<dyn Fn(String, bool, &mut Window, &mut App)>;

#[derive(Clone)]
pub struct Choice {
    pub value: String,
    pub label: SharedString,
    pub tag: Option<SharedString>,
}

struct Menu {
    choices: Vec<Choice>,
    current: String,
    hint: Option<SharedString>,
    pick: Pick,
}

impl Menu {
    fn current(&self) -> Option<usize> {
        self.choices
            .iter()
            .position(|choice| choice.value == self.current)
    }

    fn choose(
        &self,
        index: usize,
        default: bool,
        close: &Close,
        window: &mut Window,
        cx: &mut App,
    ) {
        close(window, cx);
        if let Some(choice) = self.choices.get(index) {
            (self.pick)(choice.value.clone(), default, window, cx);
        }
    }
}

#[derive(IntoElement)]
pub struct Picker {
    id: SharedString,
    trigger: Button,
    menu: Menu,
}

impl Picker {
    pub fn new(
        id: impl Into<SharedString>,
        trigger: Button,
        choices: Vec<Choice>,
        current: String,
        pick: Pick,
    ) -> Self {
        Self {
            id: id.into(),
            trigger,
            menu: Menu {
                choices,
                current,
                hint: None,
                pick,
            },
        }
    }

    pub fn hint(mut self, hint: Option<&'static str>) -> Self {
        self.menu.hint = hint.map(SharedString::from);
        self
    }
}

fn first(at: usize, count: usize) -> usize {
    at.saturating_sub(SHOWN / 2)
        .min(count.saturating_sub(SHOWN))
}

fn place(trigger: Bounds<Pixels>, row: usize) -> (Anchor, Point<Pixels>) {
    let middle = 1. + PAD + ROW * row as f32 + ROW / 2.;

    (
        Anchor::TopLeft,
        Point::new(
            trigger.left() + px(INSET - 1. - PAD - INDENT),
            trigger.center().y - px(middle),
        ),
    )
}

impl RenderOnce for Picker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let menu = Rc::new(self.menu);
        let wheel = SharedString::from(format!("{id}/wheel"));
        let scroll = smooth::smooth(wheel.clone(), window, cx);
        let active =
            window.use_keyed_state(SharedString::from(format!("{id}/active")), cx, |_, _| {
                None::<usize>
            });

        let count = menu.choices.len();
        let at = menu.current().unwrap_or(0);
        let top = first(at, count);
        let opened = {
            let active = active.clone();
            move |_: &mut Window, cx: &mut App| {
                scroll.jump(px(ROW * top as f32));
                active.update(cx, |active, _| *active = Some(at));
            }
        };
        let keys = {
            let menu = menu.clone();
            let active = active.clone();
            let scroll = smooth::smooth(wheel.clone(), window, cx);
            move |event: &KeyDownEvent, close: &Close, window: &mut Window, cx: &mut App| {
                let last = menu.choices.len().saturating_sub(1);
                let at = active.read(cx).or(menu.current()).unwrap_or(0);
                let next = match event.keystroke.key.as_str() {
                    "up" => at.saturating_sub(1),
                    "down" => (at + 1).min(last),
                    "enter" => {
                        menu.choose(at, event.keystroke.modifiers.control, close, window, cx);
                        return true;
                    }
                    _ => return false,
                };
                scroll.glide(px(ROW * first(next, menu.choices.len()) as f32));
                active.update(cx, |active, cx| {
                    *active = Some(next);
                    cx.notify();
                });
                window.refresh();
                true
            }
        };
        let content = move |close: &Close, window: &mut Window, cx: &mut App| {
            render_wheel(&menu, &wheel, &active, close, window, cx)
        };

        Pop::new(
            id,
            self.trigger,
            move |trigger| place(trigger, at - top),
            content,
        )
        .keys(keys)
        .opened(opened)
    }
}

fn render_wheel(
    menu: &Rc<Menu>,
    wheel: &SharedString,
    active: &Entity<Option<usize>>,
    close: &Close,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let palette = Palette::of(cx);
    let accent = cx.theme().primary.blend(palette.text.opacity(0.35));
    let current = menu.current();
    let hot = *active.read(cx);

    let rows = menu.choices.iter().enumerate().map(|(n, choice)| {
        let on = current == Some(n);
        let hover = active.clone();
        let picked = menu.clone();
        let close = close.clone();

        h_flex()
            .id(("choice", n))
            .relative()
            .flex_none()
            .h(px(ROW))
            .px(px(INDENT))
            .gap_4()
            .items_center()
            .rounded_lg()
            .cursor_pointer()
            .child(motion::highlight(("current", n), on, palette.selected))
            .child(motion::highlight(
                ("active", n),
                !on && hot == Some(n),
                palette.hover,
            ))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .when(on, |label| label.text_color(accent))
                    .child(choice.label.clone()),
            )
            .children(choice.tag.clone().map(|tag| {
                div()
                    .relative()
                    .text_xs()
                    .text_color(palette.muted)
                    .child(tag)
            }))
            .on_hover(move |hovered, _, cx| {
                if *hovered {
                    hover.update(cx, |active, cx| {
                        *active = Some(n);
                        cx.notify();
                    });
                }
            })
            .on_click(move |event, window, cx| {
                picked.choose(n, event.modifiers().control, &close, window, cx)
            })
    });

    let list = v_flex()
        .id("wheel")
        .h(px(ROW * SHOWN.min(menu.choices.len()) as f32))
        .overflow_y_scroll()
        .children(rows.map(motion::edge));
    let list = smooth::region(wheel.clone(), list, window, cx).line(px(ROW / 3.));

    v_flex()
        .p(px(PAD))
        .popover_style(cx)
        .text_sm()
        .text_color(cx.theme().popover_foreground)
        .child(list)
        .children(menu.hint.clone().map(|hint| {
            div()
                .px(px(INDENT))
                .pt_1()
                .pb_0p5()
                .text_xs()
                .italic()
                .text_color(palette.muted)
                .child(hint)
        }))
        .into_any_element()
}
