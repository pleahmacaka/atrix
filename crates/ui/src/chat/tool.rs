use agent_client_protocol::v1::schema::ToolCallStatus;
use gpui_kit::assets::IconName;
use gpui_kit::base::SelectableText;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Hsla, Rems, SharedString, Stateful, Window, div, rems,
};

use super::Chat;
use super::blocks::{clock, status_mark};
use crate::motion;
use crate::style::Palette;
use crate::transcript::{Detail, Item, Mark, Output};

type Entry = (usize, String, SharedString, ToolCallStatus);

impl Chat {
    fn toggle_tool(&mut self, id: String, index: usize, cx: &mut Context<Self>) {
        if !self.expanded.remove(&id) {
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
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let size = rems(0.8125 * self.scales.1);
        let entries = tools
            .iter()
            .enumerate()
            .filter_map(|(n, tool)| match tool {
                Item::Tool {
                    id, title, status, ..
                } => Some((n, (start + n, id.clone(), title.clone().into(), *status))),
                _ => None,
            })
            .collect();

        motion::presence_list(("tool-rows", start), entries, window, cx)
            .iter()
            .map(|phase| {
                let row = self.render_tool(&phase.value, size, palette, window, cx);
                motion::row(phase, row)
            })
            .collect()
    }

    fn render_tool(
        &self,
        entry: &Entry,
        size: Rems,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (at, status) = (entry.0, entry.3);
        let detail = match self.transcript.items.get(at) {
            Some(Item::Tool { detail, .. }) => Some(detail.as_ref()),
            _ => None,
        };
        let open = self.expanded.contains(&entry.1);
        let body = motion::presence(("tool-body", at), open.then_some(()), window, cx);
        let body: Vec<AnyElement> = body
            .iter()
            .map(|phase| {
                let detail = detail.map(|detail| ToolDetail {
                    at,
                    detail: detail.clone(),
                    status,
                });
                motion::row(phase, div().children(detail))
            })
            .collect();

        v_flex()
            .gap_1p5()
            .text_size(size)
            .text_color(palette.muted)
            .child(self.render_tool_head(entry, detail, palette, window, cx))
            .children(body)
    }

    fn render_tool_head(
        &self,
        (at, id, title, status): &Entry,
        detail: Option<&Detail>,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (at, status) = (*at, *status);
        let open = self.expanded.contains(id);
        let (muted, text) = (palette.muted, palette.text);
        let took = detail.and_then(|detail| detail.took).map(clock);
        let mark = motion::slot(
            motion::presence(("tool-status", at), Some(status), window, cx),
            |status| status_mark(*status, palette),
        );
        let id = id.to_owned();
        let head = h_flex()
            .id(("tool", at))
            .gap_2()
            .pl_2()
            .child(Icon::new(IconName::Wrench).size_3p5())
            .child(div().flex_1().min_w_0().truncate().child(title.clone()))
            .children(took.map(|took| div().flex_none().child(took)))
            .child(mark.flex_none())
            .child(motion::chevron(("tool-chevron", at), open))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_tool(id.clone(), at, cx)));

        motion::hovered(("tool", at), head, window, cx, move |row, t| {
            row.text_color(motion::mix(muted, text, t))
        })
        .into_any_element()
    }
}

#[derive(IntoElement)]
struct ToolDetail {
    at: usize,
    detail: Detail,
    status: ToolCallStatus,
}

impl RenderOnce for ToolDetail {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let Self { at, detail, status } = self;
        let tone = if status == ToolCallStatus::Failed {
            palette.danger
        } else {
            palette.text
        };
        let output: Vec<AnyElement> = detail
            .output
            .into_iter()
            .enumerate()
            .map(|(n, output)| {
                ToolOutput {
                    key: format!("{at}/{n}"),
                    output,
                    tone,
                }
                .into_any_element()
            })
            .collect();

        v_flex()
            .pl_6()
            .gap_2()
            .when_some(detail.input, |body, input| {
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
}

impl RenderOnce for ToolOutput {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let Self { key, output, tone } = self;

        match output {
            Output::Text(text) => well(format!("tool-output/{key}"), &palette)
                .text_color(tone)
                .child(SelectableText::new(
                    SharedString::from(format!("tool-output-text/{key}")),
                    SharedString::from(text),
                ))
                .into_any_element(),
            Output::Diff { path, lines } => {
                let lines = lines
                    .iter()
                    .map(|(mark, line)| diff_line(*mark, line, &palette));

                v_flex()
                    .gap_1()
                    .child(div().truncate().child(SharedString::from(path)))
                    .child(well(format!("tool-diff/{key}"), &palette).children(lines))
                    .into_any_element()
            }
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

fn diff_line(mark: Mark, line: &str, palette: &Palette) -> Div {
    let (sign, color) = match mark {
        Mark::Added => ("+ ", palette.live),
        Mark::Removed => ("- ", palette.danger),
        Mark::Kept => ("  ", palette.muted),
    };

    div()
        .text_color(color)
        .child(SharedString::from(format!("{sign}{line}")))
}
