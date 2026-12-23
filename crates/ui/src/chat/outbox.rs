use std::f32::consts::PI;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, AnyElement, Context, Div, SharedString, Stateful, Task, Window, div, px, radians,
    relative,
};

use super::Chat;
use super::attach::Attachment;
use super::subagents::relayed;
use crate::motion;
use crate::style::Palette;
use crate::touch::Touch;

const FEW: usize = 3;

const LAYER: f32 = 4.;

const TUCK: Duration = Duration::from_secs(5);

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

#[derive(Clone)]
struct Queued {
    id: usize,
    order: usize,
    label: SharedString,
    full: SharedString,
    open: bool,
    toggle: Option<(bool, usize)>,
    merge: bool,
}

#[derive(Default)]
pub struct Outbox {
    items: Vec<Outgoing>,
    serial: usize,
    expanded: bool,
    open: Option<usize>,
    touched: Option<Instant>,
    shown: bool,
    armed: Option<Instant>,
    timer: Option<Task<()>>,
    steered: Vec<Outgoing>,
}

impl Outbox {
    pub fn push(&mut self, text: String, attachments: Vec<Attachment>) {
        let at = self.items.len();
        self.insert(at, text, attachments);
    }

    pub fn defer(&mut self, text: String, attachments: Vec<Attachment>) {
        self.insert(0, text, attachments);
    }

    pub fn steer(&mut self, text: String, attachments: Vec<Attachment>) {
        self.steered.push(Outgoing {
            id: 0,
            text,
            attachments,
        });
    }

    pub fn settle(&mut self) {
        self.steered.clear();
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
        self.touched = Some(Instant::now());
    }

    fn take(&mut self, id: usize) -> Option<Outgoing> {
        let at = self.items.iter().position(|item| item.id == id)?;
        let item = self.items.remove(at);
        self.expanded &= self.items.len() > FEW;
        self.open = self.open.filter(|open| *open != id);
        self.shown &= !self.items.is_empty();
        self.touched = Some(Instant::now());

        Some(item)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn tucked(&self) -> bool {
        !self.items.is_empty()
            && !self.shown
            && self
                .touched
                .is_some_and(|touched| touched.elapsed() >= TUCK)
    }
}

impl Chat {
    pub(super) fn flush(&mut self, cx: &mut Context<Self>) {
        if self.transcript.holds() || self.room.is_none() || self.partial {
            return;
        }
        let Some(next) = self.outbox.items.first().map(|item| item.id) else {
            return;
        };

        if let Some(next) = self.outbox.take(next) {
            self.post(next.text, next.attachments, cx);
        }
        cx.notify();
    }

    fn unqueue(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = self.outbox.take(id) {
            self.recall(item, window, cx);
        }
    }

    pub(super) fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel(cx);

        let mut steered = std::mem::take(&mut self.outbox.steered);
        let read = steered.len().saturating_sub(self.transcript.unread());
        for item in steered.drain(read..) {
            self.recall(item, window, cx);
        }
    }

    fn recall(&mut self, item: Outgoing, window: &mut Window, cx: &mut Context<Self>) {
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

    fn rush(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(item) = self.outbox.take(id) else {
            return;
        };

        self.outbox.items.insert(0, item);
        if self.transcript.holds() {
            self.cancel(cx);
        } else {
            self.flush(cx);
        }
        cx.notify();
    }

    fn merge(&mut self, cx: &mut Context<Self>) {
        let items = std::mem::take(&mut self.outbox.items);
        let text = items
            .iter()
            .map(|item| item.text.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let attachments = items
            .into_iter()
            .flat_map(|item| item.attachments)
            .collect();
        self.outbox.expanded = false;
        self.outbox.open = None;
        self.outbox.defer(text, attachments);

        if self.transcript.holds() {
            self.cancel(cx);
        } else {
            self.flush(cx);
        }
        cx.notify();
    }

    fn fold(&mut self, cx: &mut Context<Self>) {
        self.outbox.expanded = !self.outbox.expanded;
        cx.notify();
    }

    fn reveal(&mut self, id: usize, cx: &mut Context<Self>) {
        self.outbox.open = (self.outbox.open != Some(id)).then_some(id);
        cx.notify();
    }

    fn toggle_dock(&mut self, cx: &mut Context<Self>) {
        let open = !self.outbox.tucked();
        self.outbox.shown = !open;
        if open {
            self.outbox.touched = Instant::now().checked_sub(TUCK);
        }
        cx.notify();
    }

    pub(super) fn arm_tuck(&mut self, cx: &mut Context<Self>) {
        let Some(touched) = self.outbox.touched else {
            return;
        };
        if self.outbox.armed == Some(touched) {
            return;
        }

        self.outbox.armed = Some(touched);
        let left = TUCK.saturating_sub(touched.elapsed());
        self.outbox.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(left).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
    }

    pub(super) fn render_outbox(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let total = self.outbox.items.len();
        let tucked = self.outbox.tucked();
        let many = total > FEW;
        let stacked = many && !self.outbox.expanded;
        let toggle = many.then(|| (self.outbox.expanded, total - 1));

        let items = self
            .outbox
            .items
            .iter()
            .enumerate()
            .take(if stacked { 1 } else { total })
            .map(|(n, item)| {
                let queued = Queued {
                    id: item.id,
                    order: n + 1,
                    label: item.label(),
                    full: item.typed().trim().to_owned().into(),
                    open: self.outbox.open == Some(item.id),
                    toggle: toggle.filter(|_| n == 0),
                    merge: n == 0 && total > 1,
                };
                (item.id, queued)
            })
            .collect();
        let rows = motion::presence_list("outbox", items, window, cx);
        let layers = motion::presence("outbox-stack", stacked.then_some(()), window, cx);
        let handle = total > 0;
        let shown = !tucked;
        let peek = motion::presence("outbox-peek", handle.then_some(total), window, cx);
        let raised = motion::presence(
            "outbox-raised",
            (total > 0 && !tucked).then_some(()),
            window,
            cx,
        );
        let muted = palette.muted;

        let queue = v_flex()
            .w_full()
            .px_1()
            .pt_1()
            .rounded_2xl()
            .border_1()
            .border_color(palette.border)
            .bg(palette.raised)
            .children(rows.iter().map(|phase| {
                let row = self.render_queued(&phase.value, stacked, palette, window, cx);
                motion::row(phase, div().pb_1().child(row))
            }))
            .child(motion::band(layers, |_| {
                stack(palette)
                    .id("outbox-layers")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.fold(cx)))
                    .into_any_element()
            }));

        v_flex()
            .id("outbox")
            .w_full()
            .child(motion::band(peek, |count| {
                h_flex()
                    .w_full()
                    .justify_center()
                    .child(
                        h_flex()
                            .id("outbox-handle")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_dock(cx)))
                            .gap_1()
                            .px_3()
                            .h_5()
                            .rounded_t_lg()
                            .border_1()
                            .border_b_0()
                            .border_color(palette.border)
                            .bg(palette.raised)
                            .text_xs()
                            .text_color(muted)
                            .child(Icon::new(IconName::ChevronUp).size_3().with_spring(
                                "outbox-chevron",
                                motion::spring(shown),
                                |icon, phase| icon.rotate(radians(phase.0 * PI)),
                            ))
                            .child(SharedString::from(format!("{count} Pending"))),
                    )
                    .into_any_element()
            }))
            .children(
                (raised.first())
                    .map(|phase| motion::sink(phase, div().w_full().pb_1p5().child(queue))),
            )
            .into_any_element()
    }

    fn render_queued(
        &self,
        queued: &Queued,
        stacked: bool,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = queued.id;
        let order = motion::slot(
            motion::presence(("outbox-order", id), Some(queued.order), window, cx),
            |order| SharedString::from(order.to_string()).into_any_element(),
        );
        let toggle = motion::slot(
            motion::presence(("outbox-toggle", id), queued.toggle, window, cx),
            |(expanded, more)| {
                let button = Button::new(("outbox-fold", id))
                    .ghost()
                    .xsmall()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.fold(cx)));
                if *expanded {
                    button.icon(Icon::new(IconName::ChevronsDownUp))
                } else {
                    button.label(SharedString::from(format!("+{more}")))
                }
                .into_any_element()
            },
        );
        let merge = motion::slot(
            motion::presence(("outbox-merge", id), queued.merge.then_some(()), window, cx),
            |_| {
                Button::new(("outbox-merge-all", id))
                    .ghost()
                    .xsmall()
                    .label("Send all")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.merge(cx)))
                    .into_any_element()
            },
        );
        let label = motion::presence(
            ("outbox-label", id),
            (!queued.open).then(|| queued.label.clone()),
            window,
            cx,
        );
        let full = motion::presence(
            ("outbox-full", id),
            queued.open.then(|| queued.full.clone()),
            window,
            cx,
        );

        let (hot, track) = motion::hovering(("queued-hover", id), window, cx);
        let header = h_flex()
            .relative()
            .gap_2()
            .pl_3()
            .pr_1()
            .py_1()
            .child(
                order
                    .flex_none()
                    .min_w(px(10.))
                    .text_xs()
                    .text_color(palette.muted),
            )
            .child(
                div()
                    .id(("outbox-text", id))
                    .flex_1()
                    .min_w_0()
                    .self_stretch()
                    .flex()
                    .items_center()
                    .when(!stacked, |text| {
                        text.cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| this.reveal(id, cx)))
                    })
                    .child(motion::band(label, |label| {
                        div().truncate().child(label.clone()).into_any_element()
                    })),
            )
            .child(toggle.flex_none())
            .child(merge.flex_none())
            .child(
                Button::new(("rush", id))
                    .ghost()
                    .xsmall()
                    .reach()
                    .icon(Icon::new(IconName::ArrowRight))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.rush(id, cx))),
            )
            .child(
                Button::new(("unqueue", id))
                    .ghost()
                    .xsmall()
                    .reach()
                    .icon(Icon::new(IconName::X))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.unqueue(id, window, cx))),
            );

        v_flex()
            .id(("queued", id))
            .relative()
            .rounded_lg()
            .on_hover(track)
            .child(motion::highlight(("queued-glow", id), hot, palette.hover))
            .text_sm()
            .when(stacked, |row| {
                row.cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.fold(cx)))
            })
            .child(header)
            .child(motion::band(full, |full| {
                div()
                    .id(("outbox-full-text", id))
                    .max_h(gpui_kit::rems(16.))
                    .overflow_y_scroll()
                    .px_3()
                    .pb_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.reveal(id, cx)))
                    .child(full.clone())
                    .into_any_element()
            }))
    }
}

fn stack(palette: &Palette) -> Div {
    let layer = |width: f32| {
        div()
            .h(px(LAYER))
            .w(relative(width))
            .rounded_b_lg()
            .border_1()
            .border_t_0()
            .border_color(palette.border)
            .bg(palette.raised)
    };

    v_flex()
        .w_full()
        .items_center()
        .mt(px(-6.))
        .pb_1p5()
        .child(layer(0.96))
        .child(layer(0.92).opacity(0.7))
}
