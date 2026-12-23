use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Context, Div, Entity, Focusable, SharedString, Subscription, Task, Window, div, px, rems,
};

use super::{CHROME, Chat};
use crate::style::Palette;
use crate::touch::{MOBILE, Touch};
use crate::transcript::Item;
use crate::{menu, motion};

const DEBOUNCE: Duration = Duration::from_millis(100);

pub struct Find {
    input: Entity<InputState>,
    typed: Option<Task<()>>,
    query: String,
    hits: Vec<usize>,
    at: usize,
    _subscription: Subscription,
}

impl Find {
    pub fn focused(&self, window: &Window, cx: &gpui_kit::App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
    }

    fn counter(&self) -> SharedString {
        if self.query.trim().is_empty() {
            return SharedString::default();
        }
        if self.hits.is_empty() {
            return "0/0".into();
        }

        format!("{}/{}", self.at + 1, self.hits.len()).into()
    }
}

fn matches(blocks: &[usize], items: &[Item], query: &str, from: usize) -> Vec<usize> {
    if query.trim().is_empty() {
        return Vec::new();
    }

    let query = query.to_lowercase();
    blocks
        .iter()
        .enumerate()
        .skip(from)
        .filter(|(_, start)| match items.get(**start) {
            Some(Item::User(text) | Item::Agent { text, .. }) => {
                text.to_lowercase().contains(&query)
            }
            _ => false,
        })
        .map(|(ix, _)| ix)
        .collect()
}

impl Chat {
    pub(super) fn found(&self) -> Option<usize> {
        let find = self.find.as_ref()?;

        find.hits.get(find.at).copied()
    }

    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(find) = &self.find {
            find.input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
            return;
        }

        let input = cx.new(|cx| menu::field("Find", window, cx));
        input.update(cx, |input, cx| input.focus(window, cx));
        let subscription = cx.subscribe_in(&input, window, |this, _, event, _, cx| match event {
            InputEvent::Change => this.search_soon(cx),
            InputEvent::PressEnter { shift, .. } => this.step_find(!*shift, cx),
            InputEvent::Focus => this.recent(cx),
            InputEvent::Blur => {}
        });

        self.find = Some(Find {
            input,
            typed: None,
            query: String::new(),
            hits: Vec::new(),
            at: 0,
            _subscription: subscription,
        });
        cx.notify();
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn search_soon(&mut self, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };

        find.typed = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| this.search(cx));
        }));
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let top = self.list.logical_scroll_top().item_ix;
        let Some(find) = self.find.as_mut() else {
            return;
        };

        find.typed = None;
        find.query = find.input.read(cx).value().to_string();
        find.hits = matches(&self.blocks, &self.transcript.items, &find.query, 0);
        find.at = find.hits.iter().position(|&ix| ix >= top).unwrap_or(0);
        if let Some(ix) = self.found() {
            self.jump(ix, cx);
        }
        cx.notify();
    }

    pub(super) fn refind(&mut self, from: usize) {
        let Some(find) = self.find.as_mut() else {
            return;
        };

        let current = find.hits.get(find.at).copied();
        find.hits.retain(|&ix| ix < from);
        find.hits.extend(matches(
            &self.blocks,
            &self.transcript.items,
            &find.query,
            from,
        ));
        find.at = current
            .and_then(|current| find.hits.iter().position(|&ix| ix >= current))
            .unwrap_or(0);
    }

    fn step_find(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        if find.typed.is_some() {
            self.search(cx);
            return;
        }
        let count = find.hits.len();
        if count == 0 {
            return;
        }

        find.at = if forward {
            (find.at + 1) % count
        } else {
            (find.at + count - 1) % count
        };
        if let Some(ix) = self.found() {
            self.jump(ix, cx);
        }
    }

    pub(super) fn render_find(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let shown = self
            .find
            .as_ref()
            .map(|find| ((), (find.input.clone(), find.counter())));
        let phases = motion::presence_by("find", shown, window, cx);

        div()
            .absolute()
            .top(px(8. + if self.floating() { CHROME } else { 0. }))
            .right_6()
            .when(MOBILE, |bar| bar.left_3().right_3())
            .child(motion::slot(phases, |(input, counter)| {
                h_flex()
                    .id("find-bar")
                    .when(MOBILE, |bar| bar.w_full())
                    .occlude()
                    .gap_1()
                    .p_1()
                    .pl_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(palette.border)
                    .bg(palette.raised)
                    .shadow_md()
                    .text_sm()
                    .child(
                        div()
                            .w(rems(12.))
                            .when(MOBILE, |field| field.flex_1())
                            .child(Input::new(input).xsmall().appearance(false)),
                    )
                    .child(div().text_color(palette.muted).child(counter.clone()))
                    .child(
                        Button::new("find-previous")
                            .ghost()
                            .xsmall()
                            .reach()
                            .icon(Icon::new(IconName::ChevronUp))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.step_find(false, cx))),
                    )
                    .child(
                        Button::new("find-next")
                            .ghost()
                            .xsmall()
                            .reach()
                            .icon(Icon::new(IconName::ChevronDown))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.step_find(true, cx))),
                    )
                    .child(
                        Button::new("find-close")
                            .ghost()
                            .xsmall()
                            .reach()
                            .icon(Icon::new(IconName::X))
                            .cursor_pointer()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_find(window, cx)),
                            ),
                    )
                    .into_any_element()
            }))
    }
}
