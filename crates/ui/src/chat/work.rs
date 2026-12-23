use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use agent_client_protocol::v1::schema::{ToolCallStatus, ToolKind};
use gpui_kit::assets::IconName;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, Hsla, IntoElement, ListAlignment, ListState, RenderOnce,
    ScrollHandle, SharedString, StyleRefinement, Styled, Task, Window, div, list, px, rems,
};

use super::Chat;
use crate::style::Palette;
use crate::transcript::{Detail, Hunk, Item, Line, Mark, Output};
use crate::{motion, smooth};

const FOLD: Duration = Duration::from_secs(4);

const STREAMS: usize = 4;

const WHOLE: usize = 40;

const TALL: f32 = 24.;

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
    title: String,
    input: SharedString,
    markdown: SharedString,
}

impl WorkState {
    fn open(&self, key: &str) -> bool {
        self.manual.get(key).copied().unwrap_or(true)
    }

    pub(super) fn auto_open(&self, tool: &str) -> bool {
        self.auto
            .as_ref()
            .is_some_and(|auto| auto.id == tool && auto.open)
    }

    fn toggle(&mut self, key: &str) {
        let open = self.open(key);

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
        let existing = (work.read(cx).auto.as_ref())
            .filter(|auto| !auto.done)
            .map(|auto| auto.id.clone());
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

    pub(super) fn render_stream(
        &self,
        tool: StreamTool<'_>,
        input: &SharedString,
        cx: &mut Context<Self>,
    ) -> StreamInput {
        let id = SharedString::from(format!("stream/{}", tool.at));

        self.work.update(cx, |state, _| {
            if state.stream.len() >= STREAMS && !state.stream.contains_key(tool.id) {
                state.stream.clear();
            }
            let entry = state.stream.entry(tool.id.to_owned()).or_default();
            if entry.input != *input || entry.title != tool.title {
                let language = language_for(tool.kind, tool.title, input);
                entry.title = tool.title.to_owned();
                entry.input = input.clone();
                entry.markdown = fenced(language, input).into();
                entry.handle.scroll_to_bottom();
            }

            StreamInput {
                id,
                markdown: entry.markdown.clone(),
                scroll: entry.handle.clone(),
            }
        })
    }
}

pub(super) struct StreamTool<'a> {
    pub at: usize,
    pub id: &'a str,
    pub title: &'a str,
    pub kind: ToolKind,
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
    markdown: SharedString,
    scroll: ScrollHandle,
}

impl RenderOnce for StreamInput {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let Self {
            id,
            markdown,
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
                TextView::markdown(id, markdown)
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
    pub detail: Arc<Detail>,
    pub index: usize,
    pub named: bool,
    pub work: Entity<WorkState>,
}

impl RenderOnce for DiffCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let Self {
            key,
            detail,
            index,
            named,
            work,
        } = self;
        let Some(Output::Diff { path, .. }) = detail.output.get(index) else {
            return div();
        };
        let open = !named || work.read(cx).open(&key);
        let body = motion::presence(
            SharedString::from(format!("diff-body/{key}")),
            open.then_some(()),
            window,
            cx,
        );
        let (muted, text) = (palette.muted, palette.text);
        let toggled_work = work.clone();
        let toggled_key = key.clone();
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
                    state.toggle(&toggled_key);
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
                    .w_full()
                    .when(named, |rows| rows.border_t_1().border_color(palette.border))
                    .child(DiffRows {
                        key: SharedString::from(format!("diff-rows/{key}")),
                        detail: detail.clone(),
                        index,
                    });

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
            .children(named.then_some(header))
            .children(rows)
    }
}

#[derive(IntoElement)]
struct DiffRows {
    key: SharedString,
    detail: Arc<Detail>,
    index: usize,
}

impl RenderOnce for DiffRows {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { key, detail, index } = self;
        let hunks = hunks(&detail, index);
        let count =
            hunks.iter().map(|hunk| hunk.lines.len()).sum::<usize>() + hunks.len().max(1) - 1;
        let bar = SharedString::from(format!("{key}/scroll"));
        let clear = gpui_kit::black().opacity(0.);

        if count <= WHOLE {
            let palette = Palette::of(cx);
            let rows = div()
                .id(key)
                .py_1()
                .max_h(rems(TALL))
                .overflow_y_scroll()
                .children((0..count).map(|ix| diff_row(hunks, ix, &palette)));

            return smooth::region(bar, rows, window, cx)
                .surface(clear)
                .into_any_element();
        }

        let state = window
            .use_keyed_state(key, cx, |_, _| {
                ListState::new(0, ListAlignment::Top, px(200.))
            })
            .read(cx)
            .clone();
        if state.item_count() != count {
            state.reset_with_uniform_height(count, window.line_height());
        }
        let shown = detail.clone();
        let rows = list(state.clone(), move |ix, _, cx| {
            diff_row(self::hunks(&shown, index), ix, &Palette::of(cx))
        })
        .w_full()
        .h(rems(TALL));

        smooth::scroll(bar, state, rows, window, cx)
            .surface(clear)
            .into_any_element()
    }
}

fn hunks(detail: &Detail, index: usize) -> &[Hunk] {
    match detail.output.get(index) {
        Some(Output::Diff { hunks, .. }) => hunks,
        _ => &[],
    }
}

fn diff_row(hunks: &[Hunk], mut ix: usize, palette: &Palette) -> AnyElement {
    for hunk in hunks {
        if let Some(line) = hunk.lines.get(ix) {
            return diff_line(line, palette).into_any_element();
        }
        ix -= hunk.lines.len();
        if ix == 0 {
            break;
        }
        ix -= 1;
    }

    div()
        .w_full()
        .py_1()
        .child(div().h_px().bg(palette.border))
        .into_any_element()
}

fn diff_line(line: &Line, palette: &Palette) -> Div {
    let (background, sign, sign_color) = match line.mark {
        Mark::Added => (palette.live.opacity(0.14), "+", palette.live),
        Mark::Removed => (palette.danger.opacity(0.14), "-", palette.danger),
        Mark::Kept => (transparent(palette), " ", palette.muted),
    };
    let number = line.number.map(|line| line.to_string()).unwrap_or_default();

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
                .child(SharedString::from(number)),
        )
        .child(
            div()
                .flex_none()
                .w(rems(0.8))
                .text_color(sign_color)
                .child(SharedString::from(sign)),
        )
        .child(div().flex_1().min_w_0().child(line.text.clone()))
}

fn transparent(palette: &Palette) -> Hsla {
    palette.text.opacity(0.)
}
