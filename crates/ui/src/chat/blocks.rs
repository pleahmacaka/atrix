use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema::ToolCallStatus;
use gpui_kit::assets::IconName;
use gpui_kit::base::SelectableText;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::shimmer::ShimmerText;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, SharedString, Window, div, list, px, relative, rems};

use super::{Chat, rail};
use crate::style::Palette;
use crate::transcript::{Item, Tidy, tidy};
use crate::{mention, menu, motion, smooth};

const HISTORY: Duration = Duration::from_millis(800);

impl Chat {
    fn toggle(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.open.remove(&index) {
            self.open.insert(index);
        }
        self.relist();
        let block = self.blocks.partition_point(|&start| start <= index);
        if block > 0 {
            self.list.remeasure_items(block - 1..block);
        }
        cx.notify();
    }

    pub(super) fn relist(&mut self) {
        let dirty = self.transcript.take_dirty();
        let items = &self.transcript.items;
        let mut blocks = Vec::new();
        let mut start = 0;

        while start < items.len() {
            let mut end = start;
            if matches!(items[start], Item::Tool { .. }) {
                while end + 1 < items.len() && matches!(items[end + 1], Item::Tool { .. }) {
                    end += 1;
                }
            }
            blocks.push(start);
            start = end + 1;
        }

        let old = self.blocks.len();
        let kept = old.min(blocks.len());
        let tail = self.list.item_count() > old;
        self.list.splice(kept..old, blocks.len() - kept);
        if !tail {
            self.list.splice(blocks.len()..blocks.len(), 1);
        }
        for ix in 0..kept {
            let end = blocks.get(ix + 1).copied().unwrap_or(items.len());
            let was = self.blocks.get(ix + 1).copied().unwrap_or(self.extent);
            let changed = self.blocks[ix] != blocks[ix]
                || was != end
                || dirty.is_some_and(|dirty| dirty < end)
                || (ix + 1 == kept && blocks.len() != old);
            if changed {
                self.list.remeasure_items(ix..ix + 1);
            }
        }
        self.extent = items.len();
        if self.opened.is_some_and(|opened| opened.elapsed() > HISTORY) {
            let now = Instant::now();
            self.born.extend((old..blocks.len()).map(|ix| (ix, now)));
        }
        self.born.retain(|_, at| at.elapsed() < motion::ENTER);
        self.markers = rail::markers(&blocks, items);
        self.blocks = blocks;
        self.refind();
    }

    fn disclosure(
        &self,
        index: usize,
        icon: Option<IconName>,
        label: String,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let open = self.open.contains(&index);
        let (muted, text) = (palette.muted, palette.text);
        let row = h_flex()
            .id(("disclosure", index))
            .gap_2()
            .children(icon.map(|icon| Icon::new(icon).size_4()))
            .child(label)
            .child(motion::chevron(("chevron", index), open))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(index, cx)));

        motion::hovered(("disclosure", index), row, window, cx, move |row, t| {
            row.text_color(motion::mix(muted, text, t))
        })
    }

    fn render_tools(
        &self,
        start: usize,
        tools: &[Item],
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let size = rems(0.8125 * self.scales.1);
        let entries = tools
            .iter()
            .enumerate()
            .filter_map(|(n, tool)| match tool {
                Item::Tool { title, status, .. } => {
                    Some((n, (start + n, SharedString::from(title.clone()), *status)))
                }
                _ => None,
            })
            .collect();

        motion::presence_list(("tool-rows", start), entries, window, cx)
            .iter()
            .map(|phase| {
                let (at, title, status) = phase.value.clone();
                let mark = motion::slot(
                    motion::presence(("tool-status", at), Some(status), window, cx),
                    |status| status_mark(*status, palette),
                );
                motion::row(
                    phase,
                    h_flex()
                        .gap_2()
                        .pl_2()
                        .text_size(size)
                        .text_color(palette.muted)
                        .child(Icon::new(IconName::Wrench).size_3p5())
                        .child(div().flex_1().min_w_0().truncate().child(title))
                        .child(mark.flex_none()),
                )
            })
            .collect()
    }

    fn render_block(
        &self,
        start: usize,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let items = &self.transcript.items;
        let mut index = start;
        let Some(item) = items.get(index) else {
            return div().into_any_element();
        };

        match item {
            Item::User(text) => {
                let Tidy {
                    body,
                    files,
                    sessions,
                } = tidy(text);
                let mut chips: Vec<_> = files
                    .into_iter()
                    .map(|name| {
                        h_flex()
                            .gap_1()
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .bg(palette.raised)
                            .text_xs()
                            .text_color(palette.muted)
                            .child(Icon::new(IconName::Paperclip).size_3())
                            .child(SharedString::from(name))
                            .into_any_element()
                    })
                    .collect();
                chips.extend(sessions.into_iter().enumerate().map(|(n, (name, uri))| {
                    let link = uri.to_string();
                    let name = mention::find(&link, cx).map_or(name, |target| target.entry.label());
                    mention::chip(&uri.harness, name, palette)
                        .id(("mentioned", n))
                        .px_2()
                        .py_0p5()
                        .rounded_md()
                        .bg(palette.raised)
                        .cursor_pointer()
                        .on_click(move |_, _, cx| mention::ask(&link, cx))
                        .into_any_element()
                }));

                h_flex()
                    .justify_end()
                    .child(
                        v_flex()
                            .id(("user", index))
                            .context_menu(menu::copy_message(body.clone()))
                            .max_w(relative(0.8))
                            .items_end()
                            .gap_1p5()
                            .px_3()
                            .py_2()
                            .rounded_xl()
                            .bg(palette.bubble)
                            .when(!chips.is_empty(), |bubble| {
                                bubble.child(h_flex().flex_wrap().gap_1p5().children(chips))
                            })
                            .when(!body.is_empty(), |bubble| {
                                bubble.child(div().w_full().child(SelectableText::new(
                                    ("user-text", index),
                                    SharedString::from(body.clone()),
                                )))
                            }),
                    )
                    .into_any_element()
            }
            Item::Agent { text, .. } => div()
                .id(("agent-menu", index))
                .context_menu(menu::copy_message(text.clone()))
                .w_full()
                .min_w_0()
                .child(
                    TextView::markdown(("agent", index), text.clone())
                        .w_full()
                        .line_height(relative(1.6))
                        .selectable(true)
                        .scrollable(false),
                )
                .into_any_element(),
            Item::Thought(text) => {
                let open = self.open.contains(&index);
                let body = motion::presence(("thought", index), open.then_some(()), window, cx);
                let size = rems(0.8125 * self.scales.1);
                let text = SharedString::from(text.trim().to_owned());

                v_flex()
                    .gap_2()
                    .child(self.disclosure(
                        index,
                        Some(IconName::Brain),
                        "Thought".into(),
                        palette,
                        window,
                        cx,
                    ))
                    .children(body.iter().map(|phase| {
                        motion::row(
                            phase,
                            div()
                                .pl_6()
                                .text_size(size)
                                .text_color(palette.muted)
                                .child(text.clone()),
                        )
                    }))
                    .into_any_element()
            }
            Item::Tool { .. } => {
                while index + 1 < items.len() && matches!(items[index + 1], Item::Tool { .. }) {
                    index += 1;
                }
                let tools = &items[start..=index];
                let open = self.open.contains(&start);
                let label = if tools.len() == 1 {
                    "Used 1 tool".to_owned()
                } else {
                    format!("Used {} tools", tools.len())
                };
                let body = motion::presence(("tools", start), open.then_some(()), window, cx);
                let body: Vec<AnyElement> = body
                    .iter()
                    .map(|phase| {
                        let rows = self.render_tools(start, tools, palette, window, cx);
                        motion::row(phase, v_flex().gap_2().children(rows))
                    })
                    .collect();

                v_flex()
                    .gap_2()
                    .child(self.disclosure(start, None, label, palette, window, cx))
                    .children(body)
                    .into_any_element()
            }
            Item::Permission { .. } | Item::Question { .. } => {
                let waiting = self.pending() == Some(index);
                let phases = motion::presence(("ask-row", index), Some(waiting), window, cx);

                motion::band(phases, |waiting| {
                    if *waiting {
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .text_color(palette.muted)
                            .child(Icon::new(IconName::CircleQuestionMark).size_4())
                            .child("Waiting for your answer")
                            .into_any_element()
                    } else {
                        self.render_ask(index, item, palette, window, cx)
                            .unwrap_or_else(|| div().into_any_element())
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

        let row = div()
            .w_full()
            .max_w(rems(48.))
            .mx_auto()
            .px_6()
            .when(apart, |row| row.pb_5())
            .when(!apart, |row| row.pb_2p5())
            .when(self.back, |row| row.pl_4().pr_8())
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
        let label = self.transcript.running.then(|| {
            let elapsed = self
                .started
                .map_or(Duration::ZERO, |started| started.elapsed());
            (
                (),
                SharedString::from(format!("Working {}", clock(elapsed))),
            )
        });
        let phases = motion::presence_by("working", label, window, cx);
        let tool = match self.transcript.items.last() {
            Some(Item::Tool {
                title,
                status: ToolCallStatus::InProgress | ToolCallStatus::Pending,
                ..
            }) => Some(SharedString::from(title.clone())),
            _ => None,
        };
        let tool = motion::presence("working-tool", tool, window, cx);
        let tool = motion::slot(tool, |title| {
            div()
                .truncate()
                .text_color(Palette::of(cx).muted)
                .child(title.clone())
                .into_any_element()
        });
        let line = div()
            .w_full()
            .max_w(rems(48.))
            .mx_auto()
            .px_6()
            .when(self.back, |line| line.pl_4().pr_8())
            .children(phases.first().map(|phase| {
                motion::row(
                    phase,
                    h_flex()
                        .pb_5()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .flex_none()
                                .child(ShimmerText::new(phase.value.clone())),
                        )
                        .child(tool.min_w_0().overflow_hidden()),
                )
            }));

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
                        .child(Spinner::new().color(palette.muted))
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

fn clock(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    }
}

fn status_mark(status: ToolCallStatus, palette: &Palette) -> AnyElement {
    let (label, color) = match status {
        ToolCallStatus::Pending => ("Pending", palette.muted),
        ToolCallStatus::InProgress => {
            return h_flex()
                .flex_none()
                .gap_1p5()
                .child(Spinner::new().xsmall().color(palette.muted))
                .child("Running")
                .into_any_element();
        }
        ToolCallStatus::Completed => ("Done", palette.live),
        ToolCallStatus::Failed => ("Failed", palette.danger),
        _ => ("", palette.muted),
    };

    div()
        .flex_none()
        .text_color(color)
        .child(label)
        .into_any_element()
}
