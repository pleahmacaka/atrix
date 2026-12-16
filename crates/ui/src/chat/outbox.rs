use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, Window, div};

use super::Chat;
use super::attach::Attachment;
use super::subagents::relayed;
use crate::motion;
use crate::style::Palette;

struct Outgoing {
    id: usize,
    text: String,
    attachments: Vec<Attachment>,
}

impl Outgoing {
    fn typed(&self) -> &str {
        relayed(&self.text).map_or(&self.text, |(_, body)| body)
    }

    fn label(&self) -> SharedString {
        let text = self
            .typed()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if !text.is_empty() {
            return text.into();
        }

        self.attachments
            .iter()
            .map(Attachment::name)
            .collect::<Vec<_>>()
            .join(", ")
            .into()
    }
}

#[derive(Default)]
pub struct Outbox {
    items: Vec<Outgoing>,
    serial: usize,
}

impl Outbox {
    pub fn push(&mut self, text: String, attachments: Vec<Attachment>) {
        let at = self.items.len();
        self.insert(at, text, attachments);
    }

    pub fn defer(&mut self, text: String, attachments: Vec<Attachment>) {
        self.insert(0, text, attachments);
    }

    fn insert(&mut self, at: usize, text: String, attachments: Vec<Attachment>) {
        self.serial += 1;
        let id = self.serial;
        self.items.insert(
            at,
            Outgoing {
                id,
                text,
                attachments,
            },
        );
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

impl Chat {
    pub(super) fn flush(&mut self, cx: &mut Context<Self>) {
        if self.transcript.running || self.room.is_none() || self.outbox.is_empty() {
            return;
        }

        let next = self.outbox.items.remove(0);
        self.post(next.text, next.attachments, cx);
        cx.notify();
    }

    fn unqueue(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.outbox.items.iter().position(|item| item.id == id) else {
            return;
        };

        let item = self.outbox.items.remove(at);
        let typed = item.typed().to_owned();
        self.attachments.extend(item.attachments);
        self.input.update(cx, |input, cx| {
            let current = input.value().trim_end().to_owned();
            let text = if current.is_empty() {
                typed
            } else {
                format!("{current} {typed}")
            };
            input.set_value(text, window, cx);
            input.focus(window, cx);
        });
        self.keep(cx);
        cx.notify();
    }

    pub(super) fn render_outbox(
        &self,
        shown: bool,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let items = self
            .outbox
            .items
            .iter()
            .filter(|_| shown)
            .map(|item| (item.id, (item.id, item.label())))
            .collect();

        v_flex()
            .w_full()
            .children(
                motion::presence_list("outbox", items, window, cx)
                    .iter()
                    .map(|phase| {
                        let (id, label) = phase.value.clone();
                        let row = h_flex()
                            .gap_2()
                            .pl_3()
                            .pr_1()
                            .py_1()
                            .rounded_lg()
                            .border_1()
                            .border_color(palette.border)
                            .bg(palette.raised)
                            .text_sm()
                            .child(div().flex_1().min_w_0().truncate().child(label))
                            .child(
                                Button::new(("unqueue", id))
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::X))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.unqueue(id, window, cx)
                                    })),
                            );

                        motion::row(phase, div().pb_1p5().child(row))
                    }),
            )
            .into_any_element()
    }
}
