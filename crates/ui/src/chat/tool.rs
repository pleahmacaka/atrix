use std::sync::Arc;

use agent_client_protocol::v1::schema::{ToolCallStatus, ToolKind};
use gpui_kit::assets::IconName;
use gpui_kit::base::SelectableText;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, FollowMode, SharedString, Window, div, px, rems,
};

use super::Chat;
use super::blocks::{status_mark, took};
use super::work::{DiffCard, StreamTool, WorkState, tool_icon};
use crate::style::Palette;
use crate::touch::MOBILE;
use crate::transcript::{Detail, Item, Output};
use crate::{motion, smooth};

const RECENT: usize = 8;

const PAGE: usize = 24;

const TITLE: usize = 240;

const THOUGHT: usize = 90;

#[derive(Clone, Copy, PartialEq)]
enum Well {
    Input,
    Diff,
}

impl Chat {
    fn refit(&mut self, index: usize, grows: bool, cx: &mut Context<Self>) {
        if grows {
            self.list.set_follow_mode(FollowMode::Normal);
        }
        let block = self.blocks.partition_point(|&start| start <= index);
        if block > 0 {
            self.list.remeasure_items(block - 1..block);
        }
        cx.notify();
    }

    fn toggle_group(&mut self, start: usize, cx: &mut Context<Self>) {
        let opened = !self.open.remove(&start);
        if opened {
            self.open.insert(start);
        }
        self.refit(start, opened, cx);
    }

    fn toggle_row(&mut self, key: String, index: usize, cx: &mut Context<Self>) {
        let opened = !self.expanded.remove(&key);
        if opened {
            self.expanded.insert(key);
        }
        self.refit(index, opened, cx);
    }

    fn show_earlier(&mut self, start: usize, cx: &mut Context<Self>) {
        *self.earlier.entry(start).or_default() += PAGE;
        self.refit(start, true, cx);
    }

    fn headline(&self, title: &str, kind: ToolKind, detail: &Detail) -> SharedString {
        if kind == ToolKind::Execute
            && let Some(about) = &detail.about
        {
            return about.clone();
        }
        let line = first_line(title).trim_matches('`');
        let folder = self.entry.cwd.to_string_lossy();
        let line = line
            .replace(&format!("{folder}\\"), "")
            .replace(&format!("{folder}/"), "");

        SharedString::from(line.chars().take(TITLE).collect::<String>())
    }

    fn render_row_of(
        &self,
        at: usize,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.transcript.items.get(at) {
            Some(Item::Thought(text)) => self.render_thought(at, text, palette, window, cx),
            Some(Item::Tool {
                id,
                title,
                status,
                kind,
                detail,
            }) => {
                let row = ToolRow {
                    at,
                    id,
                    title: self.headline(title, *kind, detail),
                    status: *status,
                    kind: *kind,
                    detail,
                };
                self.render_tool(row, palette, window, cx)
            }
            _ => div().into_any_element(),
        }
    }

    fn render_thought(
        &self,
        at: usize,
        text: &str,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = text.trim();
        let long = text.contains('\n') || text.chars().nth(THOUGHT).is_some();
        let key = format!("thought/{at}");
        let open = long && self.expanded.contains(&key);
        let (muted, ink) = (palette.muted, palette.text);
        let phases = motion::presence(("thought-text", at), Some(open), window, cx);
        let body = motion::band(phases, |open| {
            if *open {
                div()
                    .child(SharedString::from(text.to_owned()))
                    .into_any_element()
            } else {
                div()
                    .truncate()
                    .child(SharedString::from(first_line(text).to_owned()))
                    .into_any_element()
            }
        });
        let row = h_flex()
            .id(("thought", at))
            .w_full()
            .items_start()
            .gap_2()
            .map(roomy)
            .child(glyph(IconName::Brain))
            .child(div().flex_1().min_w_0().child(body))
            .when(long, |row| {
                row.child(
                    div()
                        .flex_none()
                        .pt(px(3.))
                        .child(motion::chevron(("thought-chevron", at), open)),
                )
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_row(key.clone(), at, cx);
                }))
            });

        motion::hovered(("thought", at), row, window, cx, move |row, level| {
            let level = if long { level } else { 0. };
            row.text_color(motion::mix(muted, ink, level))
        })
        .into_any_element()
    }

    fn render_tool(
        &self,
        row: ToolRow<'_>,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let at = row.at;
        let detailed = row.detail.input.is_some() || !row.detail.output.is_empty();
        let open = detailed && self.expanded.contains(row.id);
        let body = motion::presence(("tool-body", at), open.then_some(()), window, cx);
        let body = motion::band(body, |()| {
            ToolDetail {
                at,
                title: row.title.clone(),
                detail: row.detail.clone(),
                work: self.work_state(),
            }
            .into_any_element()
        });

        v_flex()
            .w_full()
            .child(self.render_tool_head(&row, detailed, open, palette, window, cx))
            .child(body)
            .into_any_element()
    }

    fn render_tool_head(
        &self,
        row: &ToolRow<'_>,
        detailed: bool,
        open: bool,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let at = row.at;
        let (muted, ink) = (palette.muted, palette.text);
        let status = match row.status {
            ToolCallStatus::Pending | ToolCallStatus::InProgress if !self.transcript.running => {
                ToolCallStatus::Completed
            }
            status => status,
        };
        let phases = motion::presence(("tool-status", at), Some(status), window, cx);
        let mark = motion::inline(phases, |status| status_mark(*status, palette, window));
        let id = row.id.to_owned();
        let head = h_flex()
            .id(("tool", at))
            .w_full()
            .gap_2()
            .map(roomy)
            .child(glyph(tool_icon(row.kind)))
            .child(div().flex_1().min_w_0().truncate().child(row.title.clone()))
            .children(
                (row.detail.took).map(|elapsed| div().flex_none().text_xs().child(took(elapsed))),
            )
            .child(mark.flex_none())
            .when(detailed, |head| {
                head.child(motion::chevron(("tool-chevron", at), open))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_row(id.clone(), at, cx);
                    }))
            });

        motion::hovered(("tool", at), head, window, cx, move |head, level| {
            let level = if detailed { level } else { 0. };
            head.text_color(motion::mix(muted, ink, level))
        })
        .into_any_element()
    }

    fn well_of(&self, at: usize, cx: &Context<Self>) -> Option<Well> {
        let Some(Item::Tool {
            id,
            status,
            kind,
            detail,
            ..
        }) = self.transcript.items.get(at)
        else {
            return None;
        };
        if self.expanded.contains(id) {
            return None;
        }
        if self.work_state().read(cx).auto_open(id) {
            return Some(Well::Diff);
        }
        let writing = matches!(status, ToolCallStatus::Pending | ToolCallStatus::InProgress)
            && *kind == ToolKind::Edit
            && detail.input.is_some();

        writing.then_some(Well::Input)
    }

    fn render_well(&self, at: usize, well: Well, cx: &mut Context<Self>) -> AnyElement {
        let Some(Item::Tool {
            id,
            title,
            kind,
            detail,
            ..
        }) = self.transcript.items.get(at)
        else {
            return div().into_any_element();
        };
        let body = match (well, &detail.input) {
            (Well::Input, Some(input)) => {
                let tool = StreamTool {
                    at,
                    id,
                    title,
                    kind: *kind,
                };
                self.render_stream(tool, input, cx).into_any_element()
            }
            _ => v_flex()
                .gap_2()
                .children(diffs(at, title, detail, &self.work_state()))
                .into_any_element(),
        };

        div().w_full().pt_1p5().child(body).into_any_element()
    }

    pub(super) fn render_work(
        &self,
        start: usize,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let items = &self.transcript.items;
        let run = items[start..].iter().take_while(|item| work(item)).count();
        let group = &items[start..start + run.max(1)];
        let single = group.len() == 1;
        let open = !single && self.open.contains(&start);
        let live = (self.transcript.running && start + run >= items.len())
            .then_some(start + group.len() - 1);

        let well = live
            .filter(|_| !open)
            .and_then(|at| Some((at, self.well_of(at, cx)?)));
        let well = motion::presence(("live-well", start), well, window, cx);
        let well = motion::band(well, |(at, well)| self.render_well(*at, *well, cx));

        let rows = motion::presence(("work", start), open.then_some(()), window, cx);
        let rows = motion::band(rows, |()| {
            self.render_rows(start, group.len(), palette, window, cx)
        });

        let shown = !(single && self.transcript.redundant(&group[0]));
        let shape = motion::presence(("work-shape", start), shown.then_some(single), window, cx);
        let head = motion::band(shape, |single| {
            if *single {
                self.render_row_of(start, palette, window, cx)
            } else {
                let live = live.filter(|_| !open);
                self.render_group(start, group, live, palette, window, cx)
            }
        });

        v_flex()
            .w_full()
            .text_size(rems(0.8125 * self.scales.1))
            .text_color(palette.muted)
            .child(head)
            .child(well)
            .child(rows)
            .into_any_element()
    }

    fn render_group(
        &self,
        start: usize,
        group: &[Item],
        live: Option<usize>,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.open.contains(&start);
        let (muted, ink) = (palette.muted, palette.text);
        let live = live.and_then(|at| match self.transcript.items.get(at)? {
            item if self.transcript.redundant(item) => None,
            Item::Tool {
                title,
                kind,
                detail,
                ..
            } => Some((at, (tool_icon(*kind), self.headline(title, *kind, detail)))),
            Item::Thought(text) => Some((
                at,
                (
                    IconName::Brain,
                    SharedString::from(first_line(text).to_owned()),
                ),
            )),
            _ => None,
        });
        let live = motion::presence_by(("live-tool", start), live, window, cx);
        let live = motion::band(live, |(icon, title)| {
            h_flex()
                .w_full()
                .gap_2()
                .child(glyph(*icon))
                .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                .into_any_element()
        });
        let head = h_flex()
            .id(("work-head", start))
            .w_full()
            .gap_2()
            .map(roomy)
            .child(div().flex_none().child(summary(group)))
            .child(motion::chevron(("work-chevron", start), open))
            .child(div().flex_1().min_w_0().child(live))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_group(start, cx)));

        motion::hovered(
            ("work-head", start),
            head,
            window,
            cx,
            move |head, level| head.text_color(motion::mix(muted, ink, level)),
        )
        .into_any_element()
    }

    fn render_rows(
        &self,
        start: usize,
        count: usize,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let folded = count.saturating_sub(RECENT) / RECENT * RECENT;
        let hidden = folded.saturating_sub(self.earlier.get(&start).copied().unwrap_or(0));
        let (muted, ink) = (palette.muted, palette.text);

        let earlier = motion::presence_by(
            ("work-earlier", start),
            (hidden > 0).then_some(((), hidden)),
            window,
            cx,
        );
        let earlier = motion::band(earlier, |hidden| {
            let row = h_flex()
                .id(("earlier", start))
                .w_full()
                .gap_2()
                .map(roomy)
                .child(glyph(IconName::ChevronUp))
                .child(SharedString::from(format!("{hidden} earlier")))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.show_earlier(start, cx)));

            motion::hovered(("earlier", start), row, window, cx, move |row, level| {
                row.text_color(motion::mix(muted, ink, level))
            })
            .into_any_element()
        });

        let rows = (start + hidden..start + count).map(|at| (at, at)).collect();
        let rows: Vec<AnyElement> = motion::presence_list(("work-rows", start), rows, window, cx)
            .iter()
            .map(|phase| motion::row(phase, self.render_row_of(phase.value, palette, window, cx)))
            .collect();

        div()
            .w_full()
            .pt_1()
            .pl_1()
            .child(
                v_flex()
                    .w_full()
                    .pl_3()
                    .border_l_1()
                    .border_color(palette.border)
                    .child(earlier)
                    .children(rows),
            )
            .into_any_element()
    }
}

struct ToolRow<'a> {
    at: usize,
    id: &'a str,
    title: SharedString,
    status: ToolCallStatus,
    kind: ToolKind,
    detail: &'a Arc<Detail>,
}

fn roomy<T: Styled>(row: T) -> T {
    if MOBILE { row.py_2() } else { row.py_0p5() }
}

fn glyph(icon: IconName) -> Div {
    div()
        .flex_none()
        .pt(px(1.))
        .child(Icon::new(icon).size_3p5())
}

fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

fn diffs(
    at: usize,
    title: &str,
    detail: &Arc<Detail>,
    work: &Entity<WorkState>,
) -> Vec<AnyElement> {
    let paths: Vec<_> = (detail.output.iter().enumerate())
        .filter_map(|(index, output)| match output {
            Output::Diff { path, .. } => Some((index, path)),
            Output::Text(_) => None,
        })
        .collect();
    let single = paths.len() == 1;

    paths
        .into_iter()
        .map(|(index, path)| {
            let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
            DiffCard {
                key: format!("{at}/{index}"),
                detail: detail.clone(),
                index,
                named: !(single && title.contains(name)),
                work: work.clone(),
            }
            .into_any_element()
        })
        .collect()
}

#[derive(IntoElement)]
struct ToolDetail {
    at: usize,
    title: SharedString,
    detail: Arc<Detail>,
    work: Entity<WorkState>,
}

impl RenderOnce for ToolDetail {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let Self {
            at,
            title,
            detail,
            work,
        } = self;
        let diffs = diffs(at, &title, &detail, &work);
        let input = detail.input.iter().filter(|_| diffs.is_empty());
        let texts = detail.output.iter().filter_map(|output| match output {
            Output::Text(text) => Some(text),
            Output::Diff { .. } => None,
        });
        let parts: Vec<AnyElement> = input
            .map(|text| (palette.text, text))
            .chain(texts.map(|text| (palette.muted, text)))
            .enumerate()
            .map(|(n, (color, text))| {
                let part = div()
                    .id(SharedString::from(format!("tool-part/{at}/{n}")))
                    .max_h(rems(14.))
                    .overflow_y_scroll()
                    .px_2()
                    .py_1p5()
                    .text_color(color)
                    .when(n > 0, |part| part.border_t_1().border_color(palette.border))
                    .child(SelectableText::new(
                        SharedString::from(format!("tool-text/{at}/{n}")),
                        text.clone(),
                    ));

                smooth::region(
                    SharedString::from(format!("tool-scroll/{at}/{n}")),
                    part,
                    window,
                    cx,
                )
                .surface(gpui_kit::black().opacity(0.))
                .into_any_element()
            })
            .collect();

        v_flex()
            .w_full()
            .pl_6()
            .pt_1()
            .pb_2()
            .gap_2()
            .children(diffs)
            .when(!parts.is_empty(), |body| {
                body.child(
                    v_flex()
                        .w_full()
                        .rounded_md()
                        .border_1()
                        .border_color(palette.border)
                        .bg(palette.raised)
                        .children(parts),
                )
            })
    }
}

pub(super) fn work(item: &Item) -> bool {
    matches!(item, Item::Tool { .. } | Item::Thought(_))
}

fn summary(group: &[Item]) -> SharedString {
    let mut counts = [0usize; 6];
    for item in group {
        if let Item::Tool { kind, .. } = item {
            let slot = match kind {
                ToolKind::Execute => 0,
                ToolKind::Edit | ToolKind::Delete | ToolKind::Move => 1,
                ToolKind::Read => 2,
                ToolKind::Search => 3,
                ToolKind::Fetch => 4,
                _ => 5,
            };
            counts[slot] += 1;
        }
    }
    let names = [
        ("command", "commands"),
        ("edit", "edits"),
        ("read", "reads"),
        ("search", "searches"),
        ("fetch", "fetches"),
        ("tool", "tools"),
    ];
    let parts: Vec<String> = (counts.iter().zip(names))
        .filter(|(count, _)| **count > 0)
        .map(|(count, (one, many))| format!("{count} {}", if *count == 1 { one } else { many }))
        .collect();

    if parts.is_empty() {
        "Thought".into()
    } else {
        parts.join(", ").into()
    }
}
