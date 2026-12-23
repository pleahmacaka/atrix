#[path = "actions.rs"]
mod actions;

use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema::ToolCallStatus;
use gpui_kit::assets::IconName;
use gpui_kit::base::SelectableText;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::{Icon, Size, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, AnyElement, App, Context, Div, ElementId, SharedString, StyleRefinement, Window,
    div, list, px, relative, rems,
};

use super::Chat;
use super::tool::work;
use crate::style::Palette;
use crate::transcript::Item;
use crate::{mention, menu, motion, smooth};

const HISTORY: Duration = Duration::from_millis(800);

pub(super) fn starts(items: &[Item]) -> Vec<usize> {
    let mut blocks = Vec::new();
    let mut start = 0;

    while start < items.len() {
        let mut end = start;
        if work(&items[start]) {
            while end + 1 < items.len() && work(&items[end + 1]) {
                end += 1;
            }
        }
        blocks.push(start);
        start = end + 1;
    }

    blocks
}

impl Chat {
    pub(super) fn relist(&mut self) {
        let dirty = self.transcript.take_dirty();
        let items = &self.transcript.items;
        let blocks = starts(items);

        let old = self.blocks.len();
        let kept = old.min(blocks.len());
        let tail = self.list.item_count() > old;
        self.list.splice(kept..old, blocks.len() - kept);
        if !tail {
            self.list.splice(blocks.len()..blocks.len(), 1);
        }
        let mut fresh = kept;
        for ix in 0..kept {
            let end = blocks.get(ix + 1).copied().unwrap_or(items.len());
            let was = self.blocks.get(ix + 1).copied().unwrap_or(self.extent);
            let changed = self.blocks[ix] != blocks[ix]
                || was != end
                || dirty.is_some_and(|dirty| dirty < end)
                || (ix + 1 == kept && blocks.len() != old);
            if changed {
                fresh = fresh.min(ix);
                self.list.remeasure_items(ix..ix + 1);
            }
        }
        self.extent = items.len();
        if self.opened.is_some_and(|opened| opened.elapsed() > HISTORY) {
            let now = Instant::now();
            self.born.extend((old..blocks.len()).map(|ix| (ix, now)));
        }
        self.born.retain(|_, at| at.elapsed() < motion::ENTER);
        self.last_agent = items
            .iter()
            .rposition(|item| matches!(item, Item::Agent { .. }));
        if blocks != self.blocks {
            self.blocks = blocks;
            self.mark();
        }
        self.refind(fresh);
    }

    fn render_relay(
        &self,
        index: usize,
        thread: Option<String>,
        name: String,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
            .id(("relay", index))
            .gap_1()
            .px_2()
            .py_0p5()
            .rounded_md()
            .bg(palette.raised)
            .text_xs()
            .text_color(palette.muted)
            .child(Icon::new(IconName::Bot).size_3())
            .child(SharedString::from(format!("to {name}")))
            .when_some(thread, |chip, thread| {
                chip.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_thread(Some(thread.clone()), cx);
                    }))
            })
            .into_any_element()
    }

    fn render_block(
        &self,
        start: usize,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let items = &self.transcript.items;
        let index = start;
        let Some(item) = items.get(index) else {
            return div().into_any_element();
        };

        match item {
            Item::User(text) => {
                let said = self.memo.said(index, text);
                let relay = said.relay.as_deref().map(|order| {
                    let (thread, name) = self.relay_target(order);
                    self.render_relay(index, thread, name, palette, cx)
                });
                let mut chips: Vec<_> = relay
                    .into_iter()
                    .chain(said.files.iter().cloned().map(|name| {
                        h_flex()
                            .gap_1()
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .bg(palette.raised)
                            .text_xs()
                            .text_color(palette.muted)
                            .child(Icon::new(IconName::Paperclip).size_3())
                            .child(name)
                            .into_any_element()
                    }))
                    .collect();
                chips.extend(
                    said.sessions
                        .iter()
                        .cloned()
                        .enumerate()
                        .map(|(n, (name, uri))| {
                            let link = uri.to_string();
                            let name = mention::find(&link, cx)
                                .map_or(name, |target| target.entry.label());
                            mention::chip(&uri.harness, name, palette)
                                .id(("mentioned", n))
                                .px_2()
                                .py_0p5()
                                .rounded_md()
                                .bg(palette.raised)
                                .cursor_pointer()
                                .on_click(move |_, _, cx| mention::ask(&link, cx))
                                .into_any_element()
                        }),
                );

                let pictures = self.transcript.images.get(&index).cloned();
                let pictures = pictures.map(|pictures| {
                    h_flex().w_full().flex_wrap().gap_1p5().children(
                        pictures.into_iter().enumerate().map(|(n, image)| {
                            let id = (index << 8) + n;
                            div()
                                .id(("sent-image", id))
                                .size(rems(5.))
                                .rounded_lg()
                                .overflow_hidden()
                                .border_1()
                                .border_color(palette.border)
                                .bg(palette.raised)
                                .cursor_pointer()
                                .child(self.thumb(&image, window, cx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.view(id, image.clone(), cx);
                                }))
                        }),
                    )
                });

                let sending = self.transcript.expected(index);
                h_flex()
                    .justify_end()
                    .child(
                        v_flex()
                            .id(("user", index))
                            .children(pictures)
                            .context_menu(menu::copy_message(said.body.clone()))
                            .max_w(relative(0.8))
                            .items_end()
                            .gap_1p5()
                            .px_4()
                            .py_2()
                            .rounded_3xl()
                            .bg(palette.bubble)
                            .when(!chips.is_empty(), |bubble| {
                                bubble.child(h_flex().flex_wrap().gap_1p5().children(chips))
                            })
                            .when(!said.body.is_empty(), |bubble| {
                                bubble.child(div().w_full().child(SelectableText::new(
                                    ("user-text", index),
                                    said.body.clone(),
                                )))
                            }),
                    )
                    .with_spring(("sending", index), motion::spring(sending), |row, phase| {
                        row.opacity(1. - 0.4 * phase.0.clamp(0., 1.))
                    })
                    .into_any_element()
            }
            Item::Agent { text, live } => {
                self.render_agent(index, text, *live, palette, window, cx)
            }
            Item::Thought(_) | Item::Tool { .. } => self.render_work(start, palette, window, cx),
            Item::Permission { .. } | Item::Question { .. } => {
                let waiting = self.pending() == Some(index);
                let phases = motion::presence(("ask-row", index), Some(waiting), window, cx);

                motion::band(phases, |waiting| {
                    if *waiting {
                        div().into_any_element()
                    } else {
                        self.render_answered(index, item, palette, cx)
                    }
                })
                .into_any_element()
            }
        }
    }

    fn render_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(&start) = self.blocks.get(ix) else {
            return self.render_working(window, cx);
        };
        let palette = Palette::of(cx);
        let user = |block: Option<&usize>| {
            block
                .and_then(|&start| self.transcript.items.get(start))
                .is_some_and(|item| matches!(item, Item::User(_)))
        };
        let apart = user(Some(&start)) || user(self.blocks.get(ix + 1));
        let found = self.found() == Some(ix);

        let row = self
            .lane(div())
            .when(apart, |row| row.pb_4())
            .when(!apart, |row| row.pb_2())
            .when(ix == 0, |row| row.pt_4())
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .absolute()
                            .top(px(-4.))
                            .bottom(px(-4.))
                            .left(px(-8.))
                            .right(px(-8.))
                            .child(motion::highlight(("found", ix), found, palette.selected)),
                    )
                    .child(self.render_block(start, &palette, window, cx)),
            );
        let row = h_flex().w_full().justify_center().child(row);
        let row = motion::arrive(row, self.born.get(&ix).copied(), window, cx);

        motion::edge(row).into_any_element()
    }

    fn render_working(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let running = self.transcript.running;
        let waiting = self.transcript.waiting() && self.failed.is_none();
        let working = (running || waiting) && self.pending().is_none();
        let label = working.then(|| {
            let label = if running {
                format!("Working {}", clock(self.worked()))
            } else {
                "Working".to_owned()
            };

            ((), SharedString::from(label))
        });
        let phases = motion::presence_by("working", label, window, cx);
        let muted = Palette::of(cx).muted;
        let line = self
            .lane(div())
            .children(phases.first().map(|phase| {
                motion::row(
                    phase,
                    motion::pulse(
                        "working-pulse",
                        div().pb_5().text_color(muted).child(phase.value.clone()),
                        window,
                    ),
                )
            }))
            .children(self.render_background(window, cx));

        h_flex()
            .w_full()
            .justify_center()
            .child(line)
            .into_any_element()
    }

    pub(super) fn render_transcript(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let loading = self.failed.is_none()
            && self.transcript.items.is_empty()
            && self.queued.is_none()
            && self.entry.updated_at.is_some();
        let size = rems(0.875 * self.scales.1);

        motion::stage(
            motion::presence("transcript", Some(loading), window, cx),
            |loading| {
                if *loading {
                    v_flex()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .text_color(palette.muted)
                        .child(motion::spinner(Size::Medium, palette.muted, window))
                        .child("Loading conversation")
                        .into_any_element()
                } else {
                    div()
                        .size_full()
                        .relative()
                        .text_size(size)
                        .child(smooth::scroll(
                            "transcript-scroll",
                            self.list.clone(),
                            list(
                                self.list.clone(),
                                cx.processor(|this, ix: usize, window, cx| {
                                    this.render_row(ix, window, cx)
                                }),
                            )
                            .size_full(),
                            window,
                            cx,
                        ))
                        .into_any_element()
                }
            },
        )
    }
}

pub(super) fn clock(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    }
}

impl Chat {
    pub(super) fn prose(&self, id: impl Into<ElementId>, text: &str, cx: &App) -> TextView {
        let theme = cx.theme();
        let palette = Palette::of(cx);
        let style = TextViewStyle {
            paragraph_gap: rems(0.5),
            highlight_theme: theme.highlight_theme.clone(),
            code_block: StyleRefinement::default()
                .rounded_xl()
                .border_1()
                .border_color(palette.border)
                .bg(palette.raised),
            is_dark: theme.is_dark(),
            ..TextViewStyle::default()
        };

        let id = id.into();
        let shown = self.memo.prose(&id, text).shown.clone();

        TextView::markdown(id, shown)
            .style(style)
            .w_full()
            .line_height(relative(1.5))
            .selectable(true)
            .scrollable(false)
    }
}

pub(super) fn took(elapsed: Duration) -> String {
    let millis = elapsed.as_millis();
    if millis < 1000 {
        format!("{millis}ms")
    } else if millis < 60_000 {
        format!("{:.1}s", elapsed.as_secs_f32())
    } else {
        clock(elapsed)
    }
}

pub(super) fn status_mark(
    status: ToolCallStatus,
    palette: &Palette,
    window: &Window,
) -> AnyElement {
    match status {
        ToolCallStatus::Pending | ToolCallStatus::InProgress => {
            motion::spinner(Size::XSmall, palette.muted, window)
        }
        ToolCallStatus::Failed => div()
            .text_color(palette.danger)
            .child("Failed")
            .into_any_element(),
        _ => div().into_any_element(),
    }
}
