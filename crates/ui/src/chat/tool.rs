use agent_client_protocol::v1::schema::{ToolCallStatus, ToolKind};
use gpui_kit::base::SelectableText;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, Hsla, SharedString, Stateful, Window, div, rems,
};

use super::Chat;
use super::blocks::{status_mark, took};
use super::work::{DiffCard, StreamTool, WorkState, tool_icon};
use crate::motion;
use crate::style::Palette;
use crate::transcript::{Detail, Item, Output};

type Entry = (usize, String, SharedString, ToolCallStatus, ToolKind);

impl Chat {
    fn toggle_tool(&mut self, id: String, index: usize, cx: &mut Context<Self>) {
        let work = self.work_state();
        let auto = work.read(cx).auto_open(&id);
        if auto && !self.expanded.contains(&id) {
            let work_id = id.clone();
            work.update(cx, |state, cx| {
                state.close_auto(&work_id);
                cx.notify();
            });
        } else if !self.expanded.remove(&id) {
            self.expanded.insert(id);
        }
        let block = self.blocks.partition_point(|&start| start <= index);
        if block > 0 {
            self.list.remeasure_items(block - 1..block);
        }
        cx.notify();
    }

    pub(super) fn render_tools(
        &self,
        start: usize,
        tools: &[Item],
        live_at: Option<usize>,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let entries: Vec<(usize, Entry)> = tools
            .iter()
            .enumerate()
            .filter_map(|(n, tool)| {
                let at = start + n;
                entry_of(at, Some(tool)).map(|entry| (at, entry))
            })
            .collect();

        motion::presence_list(("tool-rows", start), entries, window, cx)
            .iter()
            .map(|phase| {
                let live = live_at == Some(phase.value.0);
                let row = self.render_tool(&phase.value, live, palette, window, cx);
                motion::row(phase, row)
            })
            .collect()
    }

    fn render_tool(
        &self,
        entry: &Entry,
        live: bool,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (at, status, kind) = (entry.0, entry.3, entry.4);
        let detail = match self.transcript.items.get(at) {
            Some(Item::Tool { detail, .. }) => Some(detail.as_ref()),
            _ => None,
        };
        let work = self.work_state();
        let auto = work.read(cx).auto_open(&entry.1);
        let open = self.expanded.contains(&entry.1) || auto;
        let body = motion::presence(("tool-body", at), open.then_some(()), window, cx);
        let streaming =
            live && matches!(status, ToolCallStatus::Pending | ToolCallStatus::InProgress);
        let input = detail
            .and_then(|detail| detail.input.clone())
            .filter(|input| !input.is_empty());
        let omit_input = streaming && input.is_some();
        let body: Vec<AnyElement> = body
            .iter()
            .map(|phase| {
                let detail = detail.map(|detail| ToolDetail {
                    at,
                    detail: detail.clone(),
                    status,
                    work: work.clone(),
                    tool_id: entry.1.clone(),
                    omit_input,
                });
                motion::row(phase, div().children(detail))
            })
            .collect();
        let stream_value = if streaming { input } else { None };
        let stream = motion::presence_by(
            ("stream", at),
            stream_value.map(|input| ((), input)),
            window,
            cx,
        );
        let stream: Vec<AnyElement> = stream
            .iter()
            .map(|phase| {
                let well = self.render_stream(
                    StreamTool {
                        at,
                        id: &entry.1,
                        title: entry.2.as_ref(),
                        kind,
                    },
                    &phase.value,
                    cx,
                );
                motion::row(phase, div().pl_6().child(well))
            })
            .collect();
        let size = rems(0.8125 * self.scales.1);

        v_flex()
            .gap_1p5()
            .text_size(size)
            .text_color(palette.muted)
            .child(self.render_tool_head(entry, detail, open, palette, window, cx))
            .children(stream)
            .children(body)
    }

    fn render_tool_head(
        &self,
        entry: &Entry,
        detail: Option<&Detail>,
        open: bool,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (at, id, title, status, kind) = entry;
        let (at, status, kind) = (*at, *status, *kind);
        let (muted, text) = (palette.muted, palette.text);
        let took = detail.and_then(|detail| detail.took).map(took);
        let active = window.is_window_active();
        let mark = motion::slot(
            motion::presence(("tool-status", at), Some(status), window, cx),
            |status| status_mark(*status, active, palette),
        );
        let id = id.clone();
        let head = h_flex()
            .id(("tool", at))
            .gap_2()
            .pl_2()
            .child(Icon::new(tool_icon(kind)).size_3p5())
            .child(div().flex_1().min_w_0().truncate().child(title.clone()))
            .children(took.map(|took| div().flex_none().child(took)))
            .child(mark.flex_none())
            .child(motion::chevron(("tool-chevron", at), open))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_tool(id.clone(), at, cx);
            }));

        motion::hovered(("tool", at), head, window, cx, move |row, t| {
            row.text_color(motion::mix(muted, text, t))
        })
        .into_any_element()
    }

    pub(super) fn render_work(
        &self,
        start: usize,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_auto_diff(cx);
        let items = &self.transcript.items;
        let run = items[start..].iter().take_while(|item| work(item)).count();
        let group = &items[start..start + run.max(1)];
        let thoughts = group
            .iter()
            .filter(|item| matches!(item, Item::Thought(_)))
            .count();
        let tools = group.len() - thoughts;
        let icon = (tools == 0).then_some(gpui_kit::assets::IconName::Brain);
        let label = work_label(thoughts, tools);
        let open = self.open.contains(&start);
        let live: Option<(String, usize)> = if self.transcript.running && start + run >= items.len()
        {
            group
                .iter()
                .enumerate()
                .rev()
                .find_map(|(n, item)| match item {
                    Item::Tool { id, .. } => Some((id.clone(), start + n)),
                    _ => None,
                })
        } else {
            None
        };
        let live_at = live.as_ref().map(|(_, at)| *at);
        let live_value = if open { None } else { live };
        let live_phases = motion::presence_by(("live-tool", start), live_value, window, cx);
        let live_rows: Vec<AnyElement> = live_phases
            .iter()
            .filter_map(|phase| {
                let at = phase.value;
                let entry = entry_of(at, self.transcript.items.get(at))?;
                Some(motion::row(
                    phase,
                    self.render_tool(&entry, true, palette, window, cx),
                ))
            })
            .collect();
        let body = motion::presence(("work", start), open.then_some(()), window, cx);
        let body: Vec<AnyElement> = body
            .iter()
            .map(|phase| {
                let rows = self.render_runs(start, group, live_at, palette, window, cx);
                motion::row(phase, v_flex().gap_2().children(rows))
            })
            .collect();

        let head = h_flex()
            .gap_3()
            .items_start()
            .child(
                div()
                    .flex_none()
                    .child(self.disclosure(start, icon, label, palette, window, cx)),
            )
            .child(v_flex().flex_1().min_w_0().children(live_rows));

        v_flex()
            .gap_2()
            .child(head)
            .children(body)
            .into_any_element()
    }

    fn render_runs(
        &self,
        start: usize,
        group: &[Item],
        live_at: Option<usize>,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let size = rems(0.8125 * self.scales.1);
        let mut rows = Vec::new();
        let mut at = 0;

        while at < group.len() {
            if let Item::Thought(text) = &group[at] {
                rows.push(
                    h_flex()
                        .items_start()
                        .gap_2()
                        .text_size(size)
                        .text_color(palette.muted)
                        .child(
                            Icon::new(gpui_kit::assets::IconName::Brain)
                                .size_4()
                                .flex_none(),
                        )
                        .child(SharedString::from(text.trim().to_owned()))
                        .into_any_element(),
                );
                at += 1;
                continue;
            }
            let run = (group[at..].iter())
                .take_while(|item| matches!(item, Item::Tool { .. }))
                .count();
            rows.extend(self.render_tools(
                start + at,
                &group[at..at + run],
                live_at,
                palette,
                window,
                cx,
            ));
            at += run;
        }

        rows
    }
}

fn entry_of(at: usize, item: Option<&Item>) -> Option<Entry> {
    match item {
        Some(Item::Tool {
            id,
            title,
            status,
            kind,
            ..
        }) => Some((
            at,
            id.clone(),
            SharedString::from(title.clone()),
            *status,
            *kind,
        )),
        _ => None,
    }
}

#[derive(IntoElement)]
struct ToolDetail {
    at: usize,
    detail: Detail,
    status: ToolCallStatus,
    work: Entity<WorkState>,
    tool_id: String,
    omit_input: bool,
}

impl RenderOnce for ToolDetail {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let Self {
            at,
            detail,
            status,
            work,
            tool_id,
            omit_input,
        } = self;
        let Detail { input, output, .. } = detail;
        let tone = if status == ToolCallStatus::Failed {
            palette.danger
        } else {
            palette.text
        };
        let output: Vec<AnyElement> = output
            .into_iter()
            .enumerate()
            .map(|(n, output)| {
                ToolOutput {
                    key: format!("{at}/{n}"),
                    output,
                    tone,
                    work: work.clone(),
                    tool_id: tool_id.clone(),
                }
                .into_any_element()
            })
            .collect();
        let input = if omit_input { None } else { input };

        v_flex()
            .pl_6()
            .gap_2()
            .when_some(input, |body, input| {
                let text = SelectableText::new(
                    SharedString::from(format!("tool-input-text/{at}")),
                    SharedString::from(input),
                );
                let input = well(format!("tool-input/{at}"), &palette)
                    .text_color(palette.text)
                    .child(text);
                body.child(section("Input", input))
            })
            .when(!output.is_empty(), |body| {
                body.child(section("Output", v_flex().gap_2().children(output)))
            })
    }
}

#[derive(IntoElement)]
struct ToolOutput {
    key: String,
    output: Output,
    tone: Hsla,
    work: Entity<WorkState>,
    tool_id: String,
}

impl RenderOnce for ToolOutput {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let Self {
            key,
            output,
            tone,
            work,
            tool_id,
        } = self;

        match output {
            Output::Text(text) => well(format!("tool-output/{key}"), &palette)
                .text_color(tone)
                .child(SelectableText::new(
                    SharedString::from(format!("tool-output-text/{key}")),
                    SharedString::from(text),
                ))
                .into_any_element(),
            Output::Diff { path, hunks } => DiffCard {
                key,
                tool: tool_id,
                path,
                hunks,
                work,
            }
            .into_any_element(),
        }
    }
}

fn section(label: &'static str, content: impl IntoElement) -> Div {
    v_flex()
        .gap_1()
        .child(div().text_xs().child(label))
        .child(content)
}

fn well(id: String, palette: &Palette) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .max_h(rems(16.))
        .overflow_y_scroll()
        .px_2()
        .py_1p5()
        .rounded_md()
        .bg(palette.raised)
}

pub(super) fn work(item: &Item) -> bool {
    matches!(item, Item::Tool { .. } | Item::Thought(_))
}

fn work_label(thoughts: usize, tools: usize) -> String {
    let used = match tools {
        1 => "1 tool".to_owned(),
        n => format!("{n} tools"),
    };

    match (thoughts, tools) {
        (_, 0) => "Thought".to_owned(),
        (0, _) => format!("Used {used}"),
        _ => format!("Thought, used {used}"),
    }
}
