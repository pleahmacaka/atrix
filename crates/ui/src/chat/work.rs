use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use agent_client_protocol::v1::schema::{ToolCallStatus, ToolKind};
use gpui_kit::assets::IconName;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, Hsla, IntoElement, RenderOnce, ScrollHandle,
    SharedString, StyleRefinement, Styled, Task, Window, div, rems,
};

use super::Chat;
use crate::motion;
use crate::style::Palette;
use crate::transcript::{Hunk, Item, Line, Mark, Output};

const FOLD: Duration = Duration::from_secs(4);

#[derive(Default)]
pub(super) struct WorkState {
    auto: Option<AutoDiff>,
    manual: HashMap<String, bool>,
    stream: HashMap<String, StreamState>,
}

struct AutoDiff {
    id: String,
    open: bool,
    done: bool,
    timer: Option<Task<()>>,
}

#[derive(Default)]
struct StreamState {
    handle: ScrollHandle,
    hash: u64,
}

impl WorkState {
    fn open(&self, key: &str, tool: &str) -> bool {
        if let Some(&open) = self.manual.get(key) {
            return open;
        }

        match &self.auto {
            Some(auto) if auto.id == tool => auto.open,
            _ => true,
        }
    }

    pub(super) fn auto_open(&self, tool: &str) -> bool {
        self.auto
            .as_ref()
            .is_some_and(|auto| auto.id == tool && auto.open)
    }

    pub(super) fn close_auto(&mut self, tool: &str) {
        if let Some(auto) = self.auto.as_mut()
            && auto.id == tool
        {
            auto.open = false;
        }
    }

    fn toggle(&mut self, key: &str, tool: &str) {
        let open = self.open(key, tool);

        self.manual.insert(key.to_owned(), !open);
    }
}

impl Chat {
    pub(super) fn work_state(&self) -> Entity<WorkState> {
        self.work.clone()
    }

    pub(super) fn sync_auto_diff(&self, cx: &mut Context<Self>) {
        let items = &self.transcript.items;
        let newest = if self.transcript.running {
            let from = items
                .iter()
                .rposition(|item| matches!(item, Item::User(_)))
                .map_or(0, |ix| ix + 1);

            items[from..].iter().rev().find_map(|item| match item {
                Item::Tool {
                    id, status, detail, ..
                } if detail
                    .output
                    .iter()
                    .any(|output| matches!(output, Output::Diff { .. })) =>
                {
                    Some((id.clone(), *status))
                }
                _ => None,
            })
        } else {
            None
        };

        let work = self.work_state();
        let existing = work.read(cx).auto.as_ref().map(|auto| auto.id.clone());
        let target = newest.or_else(|| {
            let id = existing?;
            let status = items
                .iter()
                .find_map(|item| match item {
                    Item::Tool {
                        id: known, status, ..
                    } if *known == id => Some(if self.transcript.running {
                        *status
                    } else {
                        ToolCallStatus::Completed
                    }),
                    _ => None,
                })
                .unwrap_or(ToolCallStatus::Completed);

            Some((id, status))
        });

        let schedule = work.update(cx, |state, _| {
            let (id, status) = target?;
            let completed = !matches!(status, ToolCallStatus::Pending | ToolCallStatus::InProgress);
            if !state.auto.as_ref().is_some_and(|auto| auto.id == id) {
                state.auto = Some(AutoDiff {
                    id: id.clone(),
                    open: true,
                    done: false,
                    timer: None,
                });
            }
            let auto = state.auto.as_mut()?;
            if completed && !auto.done {
                auto.done = true;

                Some(id)
            } else {
                None
            }
        });

        let Some(id) = schedule else {
            return;
        };
        let state = work.clone();
        let timer_id = id.clone();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FOLD).await;
            state.update(cx, |state, cx| {
                if let Some(auto) = state.auto.as_mut()
                    && auto.id == timer_id
                {
                    auto.open = false;
                    auto.timer = None;
                    cx.notify();
                }
            });
            let _ = this.update(cx, |_, cx| cx.notify());
        });
        work.update(cx, |state, _| {
            if let Some(auto) = state.auto.as_mut()
                && auto.id == id
            {
                auto.timer = Some(task);
            }
        });
    }

    pub(super) fn stream_handle(
        &self,
        tool: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) -> ScrollHandle {
        let work = self.work_state();
        let hash = hash_text(text);

        work.update(cx, |state, _| {
            let entry = state.stream.entry(tool.to_owned()).or_default();
            if entry.hash != hash {
                entry.hash = hash;
                entry.handle.scroll_to_bottom();
            }

            entry.handle.clone()
        })
    }

    pub(super) fn render_stream(
        &self,
        tool: StreamTool<'_>,
        input: &str,
        cx: &mut Context<Self>,
    ) -> StreamInput {
        let language = language_for(tool.kind, tool.title, input);
        let scroll = self.stream_handle(tool.id, input, cx);

        StreamInput {
            id: SharedString::from(format!("stream/{}", tool.at)),
            text: input.to_owned(),
            language: language.to_owned(),
            scroll,
        }
    }
}

pub(super) struct StreamTool<'a> {
    pub at: usize,
    pub id: &'a str,
    pub title: &'a str,
    pub kind: ToolKind,
}

fn hash_text(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);

    hasher.finish()
}

pub(super) fn tool_icon(kind: ToolKind) -> IconName {
    match kind {
        ToolKind::Read => IconName::Eye,
        ToolKind::Edit => IconName::SquarePen,
        ToolKind::Delete => IconName::Trash,
        ToolKind::Move => IconName::MoveRight,
        ToolKind::Search => IconName::Search,
        ToolKind::Execute => IconName::Terminal,
        ToolKind::Think => IconName::Brain,
        ToolKind::Fetch => IconName::Globe,
        ToolKind::SwitchMode => IconName::ArrowLeftRight,
        _ => IconName::Wrench,
    }
}

fn language_for(kind: ToolKind, title: &str, input: &str) -> &'static str {
    if kind == ToolKind::Execute {
        return "bash";
    }

    for text in [title, input] {
        if let Some(language) = language_in(text) {
            return language;
        }
    }

    "text"
}

fn language_in(text: &str) -> Option<&'static str> {
    for token in text.split(|character: char| {
        character.is_whitespace()
            || matches!(
                character,
                '"' | '\'' | '`' | ',' | ';' | ':' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>'
            )
    }) {
        let token = token.trim_end_matches(['.', ',', ';', ':', ')', ']']);
        let name = token.rsplit(['/', '\\']).next().unwrap_or(token);
        let Some((stem, extension)) = name.rsplit_once('.') else {
            continue;
        };
        if stem.is_empty() || extension.is_empty() || extension.len() > 10 {
            continue;
        }
        if !extension
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
        {
            continue;
        }
        if let Some(language) = language_of(&extension.to_ascii_lowercase()) {
            return Some(language);
        }
    }

    None
}

fn language_of(extension: &str) -> Option<&'static str> {
    let language = match extension {
        "rs" => "rust",
        "py" | "pyi" => "python",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "tsx" => "typescript",
        "json" => "json",
        "jsonc" => "jsonc",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "md" | "markdown" | "mdx" => "markdown",
        "html" | "htm" => "html",
        "css" => "css",
        "scss" => "scss",
        "sh" | "bash" | "zsh" => "bash",
        "ps1" => "powershell",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" => "cpp",
        "go" => "go",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "swift" => "swift",
        "rb" => "ruby",
        "php" => "php",
        "sql" => "sql",
        "xml" => "xml",
        "ini" | "cfg" => "ini",
        "lua" => "lua",
        "zig" => "zig",
        "cs" => "csharp",
        "diff" | "patch" => "diff",
        _ => return None,
    };

    Some(language)
}

#[derive(IntoElement)]
pub(super) struct StreamInput {
    id: SharedString,
    text: String,
    language: String,
    scroll: ScrollHandle,
}

impl RenderOnce for StreamInput {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let Self {
            id,
            text,
            language,
            scroll,
        } = self;
        let mut style = TextViewStyle::default().paragraph_gap(rems(0.)).code_block(
            StyleRefinement::default()
                .px_2()
                .py_1()
                .border_0()
                .bg(palette.raised)
                .rounded_md(),
        );
        style.highlight_theme = cx.theme().highlight_theme.clone();
        style.is_dark = cx.theme().is_dark();
        let markdown = fenced(&language, &text);

        div()
            .id(SharedString::from(format!("stream-well/{id}")))
            .relative()
            .w_full()
            .min_w_0()
            .max_h(rems(12.))
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .rounded_md()
            .border_1()
            .border_color(palette.border)
            .bg(palette.raised)
            .child(
                TextView::markdown(id, SharedString::from(markdown))
                    .style(style)
                    .w_full()
                    .selectable(true)
                    .scrollable(false)
                    .code_block_actions(|_, _, _| div()),
            )
    }
}

fn fenced(language: &str, code: &str) -> String {
    let mut count = 3;
    let mut run = 0;
    for character in code.chars() {
        if character == '`' {
            run += 1;
            count = count.max(run + 1);
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat(count);

    // left unclosed so each streamed chunk only appends, letting the view parse the tail instead of the whole input
    format!("{fence}{language}\n{code}")
}

#[derive(IntoElement)]
pub(super) struct DiffCard {
    pub key: String,
    pub tool: String,
    pub path: String,
    pub hunks: Vec<Hunk>,
    pub work: Entity<WorkState>,
}

impl RenderOnce for DiffCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let Self {
            key,
            tool,
            path,
            hunks,
            work,
        } = self;
        let open = work.read(cx).open(&key, &tool);
        let body = motion::presence(
            SharedString::from(format!("diff-body/{key}")),
            open.then_some(()),
            window,
            cx,
        );
        let (muted, text) = (palette.muted, palette.text);
        let toggled_work = work.clone();
        let toggled_key = key.clone();
        let toggled_tool = tool.clone();
        let header = h_flex()
            .id(SharedString::from(format!("diff-head/{key}")))
            .gap_1p5()
            .px_2()
            .py_1()
            .min_w_0()
            .text_color(muted)
            .cursor_pointer()
            .child(motion::chevron(
                SharedString::from(format!("diff-chevron/{key}")),
                open,
            ))
            .child(div().flex_1().min_w_0().truncate().child(path.clone()))
            .on_click(move |_, _, cx| {
                toggled_work.update(cx, |state, cx| {
                    state.toggle(&toggled_key, &toggled_tool);
                    cx.notify();
                });
            });
        let header = motion::hovered(
            SharedString::from(format!("diff-hover/{key}")),
            header,
            window,
            cx,
            move |header, level| header.text_color(motion::mix(muted, text, level)),
        );
        let rows: Vec<AnyElement> = body
            .iter()
            .map(|phase| {
                let content = div()
                    .id(SharedString::from(format!("diff-body-rows/{key}")))
                    .border_t_1()
                    .border_color(palette.border)
                    .max_h(rems(24.))
                    .overflow_y_scroll()
                    .children(render_hunks(&hunks, &palette));

                motion::row(phase, content)
            })
            .collect();

        v_flex()
            .w_full()
            .min_w_0()
            .rounded_md()
            .border_1()
            .border_color(palette.border)
            .bg(palette.raised)
            .overflow_hidden()
            .child(header)
            .children(rows)
    }
}

fn render_hunks(hunks: &[Hunk], palette: &Palette) -> Vec<AnyElement> {
    let mut rows = Vec::new();

    for hunk in hunks {
        rows.push(
            h_flex()
                .px_2()
                .py_0p5()
                .bg(palette.selected)
                .text_xs()
                .text_color(palette.muted)
                .child(SharedString::from(format!(
                    "@@ -{},{} +{},{} @@",
                    hunk.old_start, hunk.old_len, hunk.new_start, hunk.new_len
                )))
                .into_any_element(),
        );
        for line in &hunk.lines {
            rows.push(diff_line(line, palette).into_any_element());
        }
    }

    rows
}

fn diff_line(line: &Line, palette: &Palette) -> Div {
    let (background, sign, sign_color) = match line.mark {
        Mark::Added => (palette.live.opacity(0.14), "+", palette.live),
        Mark::Removed => (palette.danger.opacity(0.14), "-", palette.danger),
        Mark::Kept => (transparent(palette), " ", palette.muted),
    };
    let old = line.old.map(|line| line.to_string()).unwrap_or_default();
    let new = line.new.map(|line| line.to_string()).unwrap_or_default();

    h_flex()
        .w_full()
        .min_w_0()
        .px_2()
        .gap_1p5()
        .items_start()
        .bg(background)
        .text_color(palette.text)
        .child(
            div()
                .flex_none()
                .w(rems(2.5))
                .text_right()
                .text_color(palette.muted)
                .child(SharedString::from(old)),
        )
        .child(
            div()
                .flex_none()
                .w(rems(2.5))
                .text_right()
                .text_color(palette.muted)
                .child(SharedString::from(new)),
        )
        .child(
            div()
                .flex_none()
                .w(rems(0.8))
                .text_color(sign_color)
                .child(SharedString::from(sign)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(SharedString::from(line.text.clone())),
        )
}

fn transparent(palette: &Palette) -> Hsla {
    palette.text.opacity(0.)
}
