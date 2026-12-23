use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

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
    tails: HashMap<String, SharedString>,
    poll: Option<gpui_kit::Task<()>>,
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
                let open = !toggled.read(cx).open;
                let poll = open.then(|| Self::poll_shells(&toggled, cx));
                toggled.update(cx, |shells, _| {
                    shells.open = open;
                    shells.poll = poll;
                });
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
        let command = task
            .tool
            .as_ref()
            .and_then(|tool| match self.transcript.tool_of(tool)? {
                Item::Tool { title, .. } if *title != task.title => {
                    Some(SharedString::from(title.clone()))
                }
                _ => None,
            });

        Row {
            shell: task.shell,
            title: SharedString::from(task.title.clone()),
            command,
            elapsed: SharedString::from(clock(task.since.elapsed())),
            tail: tails.get(&task.id).cloned(),
        }
    }

    fn outputs(&self) -> Vec<(String, PathBuf)> {
        if self.remote.local.is_none() {
            return Vec::new();
        }

        self.transcript
            .tasks
            .running()
            .filter_map(|task| Some((task.id.clone(), task.output.clone()?)))
            .collect()
    }

    fn poll_shells(state: &Entity<Shells>, cx: &mut Context<Self>) -> gpui_kit::Task<()> {
        let state = state.downgrade();

        cx.spawn(async move |this, cx| {
            loop {
                let outputs = this.update(cx, |this, _| {
                    let running = this.transcript.tasks.running().next().is_some();
                    running.then(|| this.outputs())
                });
                let Ok(Some(outputs)) = outputs else {
                    let _ = state.update(cx, |shells, _| *shells = Shells::default());
                    break;
                };
                let tails = cx.background_executor().spawn(async move {
                    outputs
                        .into_iter()
                        .filter_map(|(id, path)| Some((id, tail(&path)?)))
                        .collect()
                });
                let tails = tails.await;
                let shown = state.update(cx, |shells, _| shells.tails = tails);
                if shown.is_err() || this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
                cx.background_executor().timer(TICK).await;
            }
        })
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
