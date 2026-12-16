use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Window, div};

use super::Chat;
use super::blocks::clock;
use crate::motion;
use crate::style::Palette;
use crate::transcript::{Item, Task};

const TICK: Duration = Duration::from_secs(1);

const TAIL_BYTES: u64 = 4096;

const TAIL_LINES: usize = 3;

#[derive(Default)]
struct Shells {
    open: bool,
    armed: Option<Instant>,
    read: Option<Instant>,
    tails: HashMap<String, SharedString>,
}

#[derive(Clone)]
struct Row {
    shell: bool,
    title: SharedString,
    command: Option<SharedString>,
    elapsed: SharedString,
    tail: Option<SharedString>,
}

impl Chat {
    pub(super) fn render_background(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let label = self.transcript.tasks.label();
        let state = window.use_keyed_state("shells", cx, |_, _| Shells::default());
        let open = state.read(cx).open && label.is_some();
        if open {
            self.refresh(&state, cx);
        }

        let rows: Vec<(String, Row)> = if open {
            let tails = &state.read(cx).tails;
            self.transcript
                .tasks
                .running()
                .map(|task| (task.id.clone(), self.row_of(task, tails)))
                .collect()
        } else {
            Vec::new()
        };
        let trigger = motion::presence_by("background", label.map(|label| ((), label)), window, cx);
        let panel = motion::presence("shells-panel", open.then_some(()), window, cx);
        let rows = motion::presence_list("shells", rows, window, cx);
        let phase = trigger.first()?;

        let palette = Palette::of(cx);
        let (muted, text) = (palette.muted, palette.text);
        let toggled = state.clone();
        let head = h_flex()
            .id("shells-trigger")
            .gap_1p5()
            .min_w_0()
            .text_color(muted)
            .cursor_pointer()
            .child(Icon::new(IconName::Terminal).size_3p5().flex_none())
            .child(div().truncate().child(phase.value.clone()))
            .child(motion::chevron("shells-chevron", open))
            .on_click(cx.listener(move |_, _, _, cx| {
                toggled.update(cx, |shells, _| shells.open = !shells.open);
                cx.notify();
            }));
        let head = motion::hovered("shells-trigger", head, window, cx, move |row, level| {
            row.text_color(motion::mix(muted, text, level))
        });
        let body = panel.first().map(|panel| {
            let list = v_flex()
                .mt_2()
                .p_1()
                .gap_0p5()
                .rounded_lg()
                .border_1()
                .border_color(palette.border)
                .bg(palette.raised)
                .children(
                    rows.iter()
                        .map(|row| motion::row(row, ShellRow(row.value.clone()))),
                );

            motion::row(panel, list)
        });

        Some(motion::row(
            phase,
            v_flex().pb_5().min_w_0().child(head).children(body),
        ))
    }

    fn row_of(&self, task: &Task, tails: &HashMap<String, SharedString>) -> Row {
        let command = task.tool.as_ref().and_then(|tool| {
            self.transcript.items.iter().find_map(|item| match item {
                Item::Tool { id, title, .. } if id == tool && *title != task.title => {
                    Some(SharedString::from(title.clone()))
                }
                _ => None,
            })
        });

        Row {
            shell: task.shell,
            title: SharedString::from(task.title.clone()),
            command,
            elapsed: SharedString::from(clock(task.since.elapsed())),
            tail: tails.get(&task.id).cloned(),
        }
    }

    fn refresh(&self, state: &Entity<Shells>, cx: &mut Context<Self>) {
        let due = |at: Option<Instant>| at.is_none_or(|at| at.elapsed() >= TICK);
        let (read, armed) = {
            let shells = state.read(cx);
            (due(shells.read), due(shells.armed))
        };

        if read {
            let tails: HashMap<String, SharedString> = self
                .transcript
                .tasks
                .running()
                .filter_map(|task| {
                    let path = task.output.as_deref()?;
                    Some((task.id.clone(), tail(path)?))
                })
                .collect();
            state.update(cx, |shells, _| {
                shells.read = Some(Instant::now());
                shells.tails = tails;
            });
        }
        if armed {
            state.update(cx, |shells, _| shells.armed = Some(Instant::now()));
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(TICK).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
    }
}

fn tail(path: &Path) -> Option<SharedString> {
    let mut file = File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(TAIL_BYTES)))
        .ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect();
    let shown = lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n");

    (!shown.is_empty()).then(|| shown.into())
}

#[derive(IntoElement)]
struct ShellRow(Row);

impl RenderOnce for ShellRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let Self(row) = self;
        let icon = if row.shell {
            IconName::Terminal
        } else {
            IconName::Bot
        };

        v_flex()
            .px_2()
            .py_1()
            .gap_0p5()
            .min_w_0()
            .child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .child(Icon::new(icon).size_3p5().flex_none())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(palette.text)
                            .child(row.title),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(palette.muted)
                            .child(row.elapsed),
                    ),
            )
            .children(row.command.map(|command| {
                div()
                    .pl_6()
                    .truncate()
                    .text_color(palette.muted)
                    .child(command)
            }))
            .children(row.tail.map(|tail| {
                div()
                    .ml_6()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(palette.bubble)
                    .text_xs()
                    .text_color(palette.muted)
                    .child(tail)
            }))
    }
}
