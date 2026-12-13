use atrix_client::SessionEntry;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::{ActiveTheme, Icon, StyledExt, ThemeStyled, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, Global, SharedString, Subscription,
    Window, anchored, deferred, div, hsla, point, px,
};

use super::devices::Listing;
use super::sessions::{key_text, live_icon};
use super::{Page, Section, Workspace};
use crate::smooth::{self, Smooth};
use crate::style::Palette;
use crate::{menu, motion};

const QUICK_ACTIONS: [(IconName, &str); 4] = [
    (IconName::SquarePen, "New session"),
    (IconName::Search, "Search sessions"),
    (IconName::Settings, "Open settings"),
    (IconName::PanelLeft, "Toggle sidebar"),
];

const ROW: f32 = 32.;

const LABEL: f32 = 28.;

const PAD: f32 = 4.;

const INDENT: f32 = 12.;

const WIDTH: f32 = 560.;

const LIST: f32 = 420.;

const FIELD: f32 = 44.;

const GAP: f32 = 16.;

const TOP: f32 = 0.18;

const DIM: f32 = 0.25;

const SCROLL: &str = "commands-scroll";

pub(super) struct Commands {
    input: Entity<InputState>,
    open: bool,
    restore: Option<FocusHandle>,
    active: usize,
    query: String,
    wide: bool,
}

impl Commands {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> (Self, Subscription) {
        let input = cx.new(|cx| menu::field("Search", window, cx));
        let subscription = cx.subscribe(&input, |_, _, event, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        });
        let commands = Self {
            input,
            open: false,
            restore: None,
            active: 0,
            query: String::new(),
            wide: true,
        };

        (commands, subscription)
    }
}

struct Searching(FocusHandle);

impl Global for Searching {}

pub(crate) fn searching(window: &Window, cx: &App) -> bool {
    cx.try_global::<Searching>()
        .is_some_and(|searching| searching.0.contains_focused(window, cx))
}

#[derive(Clone, Hash, PartialEq, Eq)]
enum Key {
    Quick(usize),
    Device(usize),
    Session(usize, String, String),
}

impl Key {
    fn id(&self, prefix: &str) -> SharedString {
        match self {
            Self::Quick(index) => format!("{prefix}/quick/{index}"),
            Self::Device(index) => format!("{prefix}/device/{index}"),
            Self::Session(device, harness, id) => format!("{prefix}/{device}/{harness}/{id}"),
        }
        .into()
    }
}

#[derive(Clone)]
enum Target {
    Quick(usize),
    Session(usize, SessionEntry),
}

#[derive(Clone)]
enum Line {
    Label(SharedString),
    Row(usize, Target),
}

impl Workspace {
    pub(super) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.commands.open {
            self.close_search(window, cx);
            return;
        }

        self.commands.restore = window.focused(cx);
        self.commands.open = true;
        self.commands.active = 0;
        let input = self.commands.input.clone();
        input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.set_global(Searching(input.focus_handle(cx)));
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.commands.open {
            return;
        }

        self.commands.open = false;
        match self.commands.restore.take() {
            Some(restore) => restore.focus(window, cx),
            None => self.focus.focus(window, cx),
        }
        cx.notify();
    }

    fn lines(&self, cx: &App) -> Vec<(Key, Line)> {
        let query = self.commands.input.read(cx).value().trim().to_lowercase();
        let hit = |texts: &[&str]| {
            texts
                .iter()
                .any(|text| text.to_lowercase().contains(&query))
        };
        let mut lines = Vec::new();
        let mut row = 0;

        for (index, (icon, label)) in QUICK_ACTIONS.iter().enumerate() {
            let shown = self.commands.wide || *icon != IconName::PanelLeft;
            if shown && hit(&[label]) {
                lines.push((Key::Quick(index), Line::Row(row, Target::Quick(index))));
                row += 1;
            }
        }

        let listed: Vec<_> = self
            .devices
            .iter()
            .enumerate()
            .filter_map(|(index, device)| match &device.listing {
                Listing::Ready(sessions) if !sessions.is_empty() && self.visible(index) => {
                    Some((index, device, sessions))
                }
                _ => None,
            })
            .collect();
        let named = listed.len() > 1;

        for (index, device, sessions) in listed {
            let name = device.remote.name.as_str();
            let found: Vec<_> = sessions
                .iter()
                .filter(|entry| {
                    !super::channels::is_channel(entry, cx)
                        && hit(&[&entry.label(), &entry.folder(), name])
                })
                .collect();
            if named && !found.is_empty() {
                lines.push((Key::Device(index), Line::Label(name.to_owned().into())));
            }
            for entry in found {
                let key = Key::Session(index, entry.harness.clone(), entry.id.clone());
                lines.push((key, Line::Row(row, Target::Session(index, entry.clone()))));
                row += 1;
            }
        }

        lines
    }

    fn row_count(lines: &[(Key, Line)]) -> usize {
        lines
            .iter()
            .filter(|(_, line)| matches!(line, Line::Row(..)))
            .count()
    }

    fn step_search(&mut self, down: bool, scroll: &Smooth, cx: &mut Context<Self>) {
        let lines = self.lines(cx);
        let count = Self::row_count(&lines);
        if count == 0 {
            return;
        }

        let active = if down {
            (self.commands.active + 1).min(count - 1)
        } else {
            self.commands.active.saturating_sub(1)
        };
        self.commands.active = active;

        let (mut head, mut top) = (0., 0.);
        for (_, line) in &lines {
            match line {
                Line::Label(_) => {
                    head = top;
                    top += LABEL;
                }
                Line::Row(row, _) if *row == active => break,
                Line::Row(..) => {
                    top += ROW;
                    head = top;
                }
            }
        }
        scroll.reveal(px(head), px(top + ROW));
        cx.notify();
    }

    fn confirm_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.commands.active;
        let target = self.lines(cx).into_iter().find_map(|(_, line)| match line {
            Line::Row(row, target) if row == active => Some(target),
            _ => None,
        });
        if let Some(target) = target {
            self.run_target(target, window, cx);
        }
    }

    fn run_target(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        self.close_search(window, cx);
        match target {
            Target::Quick(row) => self.run_quick(row, window, cx),
            Target::Session(device, entry) => self.select(device, entry, window, cx),
        }
    }

    fn run_quick(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        match row {
            0 => self.new_session(window, cx),
            1 => self.open_finder(window, cx),
            2 => {
                self.section_open = false;
                self.show(Page::Settings(Section::General), cx);
            }
            _ => {
                self.sidebar = !self.sidebar;
                cx.notify();
            }
        }
    }

    pub(super) fn render_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let phases = motion::presence("commands", self.commands.open.then_some(()), window, cx);
        let phase = phases.last()?;
        let palette = Palette::of(cx);
        let viewport = window.viewport_size();
        self.commands.wide = viewport.width >= px(super::WIDE);
        let covered = f32::from(window.insets().effective().bottom);
        let room = f32::from(viewport.height) * (1. - TOP) - covered - FIELD - PAD * 2. - GAP;
        let scroll = smooth::smooth(SCROLL, window, cx);

        let query = self.commands.input.read(cx).value().trim().to_owned();
        if query != self.commands.query {
            self.commands.query = query;
            self.commands.active = 0;
            scroll.glide(px(0.));
        }
        let lines = self.lines(cx);
        let count = Self::row_count(&lines);
        self.commands.active = self.commands.active.min(count.saturating_sub(1));

        let rows: Vec<AnyElement> = motion::presence_list("commands-lines", lines, window, cx)
            .iter()
            .map(|line| {
                let body = self.render_line(&line.value, line.leaving, &palette, window, cx);
                motion::edge(div().child(motion::row(line, body))).into_any_element()
            })
            .collect();
        let empty = motion::presence("commands-empty", (count == 0).then_some(()), window, cx);
        let list = v_flex()
            .id("commands-list")
            .max_h(px(room.clamp(ROW, LIST)))
            .overflow_y_scroll()
            .children(rows);
        let list = smooth::region(SCROLL, list, window, cx).surface(cx.theme().popover);

        let field = h_flex()
            .h(px(FIELD))
            .px(px(PAD + INDENT))
            .border_b_1()
            .border_color(palette.border)
            .child(
                Input::new(&self.commands.input)
                    .appearance(false)
                    .px_0()
                    .prefix(Icon::new(IconName::Search).text_color(palette.muted)),
            );
        let surface = v_flex()
            .w(px(WIDTH))
            .max_w(viewport.width - px(PAD * 8.))
            .popover_style(cx)
            .text_sm()
            .child(field)
            .child(div().p(px(PAD)).child(list).child(motion::band(empty, |_| {
                h_flex()
                    .h(px(ROW))
                    .px(px(INDENT))
                    .text_color(palette.muted)
                    .child("No results")
                    .into_any_element()
            })));
        let surface = if phase.leaving {
            surface
        } else {
            let (up, down) = (scroll.clone(), scroll);
            surface
                .capture_action(cx.listener(move |this, _: &MoveUp, _, cx| {
                    this.step_search(false, &up, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(move |this, _: &MoveDown, _, cx| {
                    this.step_search(true, &down, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                    this.confirm_search(window, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                    this.close_search(window, cx);
                    cx.stop_propagation();
                }))
                .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_search(window, cx)))
        };

        let overlay = div()
            .w(viewport.width)
            .h(viewport.height)
            .bg(hsla(0., 0., 0., DIM * phase.level))
            .when(!phase.leaving, |overlay| overlay.occlude())
            .child(
                v_flex()
                    .size_full()
                    .items_center()
                    .pt(viewport.height * TOP)
                    .child(motion::show(phase, surface)),
            );

        Some(
            deferred(anchored().position(point(px(0.), px(0.))).child(overlay))
                .with_priority(1)
                .into_any_element(),
        )
    }

    fn render_line(
        &self,
        line: &Line,
        leaving: bool,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (row, target) = match line {
            Line::Label(name) => {
                return h_flex()
                    .h(px(LABEL))
                    .px(px(INDENT))
                    .items_end()
                    .pb_1()
                    .text_xs()
                    .text_color(palette.muted)
                    .child(name.clone())
                    .into_any_element();
            }
            Line::Row(row, target) => (*row, target.clone()),
        };
        let key = match &target {
            Target::Quick(index) => Key::Quick(*index),
            Target::Session(device, entry) => {
                Key::Session(*device, entry.harness.clone(), entry.id.clone())
            }
        };
        let on = !leaving && self.commands.active == row;

        let base = h_flex()
            .id(key.id("command"))
            .relative()
            .flex_none()
            .h(px(ROW))
            .px(px(INDENT))
            .gap_3()
            .items_center()
            .rounded_lg()
            .cursor_pointer()
            .child(motion::highlight(key.id("command-hot"), on, palette.hover))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered && this.commands.active != row {
                    this.commands.active = row;
                    cx.notify();
                }
            }))
            .on_click({
                let target = target.clone();
                cx.listener(move |this, _, window, cx| this.run_target(target.clone(), window, cx))
            });

        match target {
            Target::Quick(index) => {
                let Some((icon, label)) = QUICK_ACTIONS.get(index).copied() else {
                    return base.into_any_element();
                };
                base.child(Icon::new(icon).relative().text_color(palette.muted))
                    .child(div().relative().child(label))
                    .into_any_element()
            }
            Target::Session(device, entry) => {
                let Some(known) = self.devices.get(device) else {
                    return base.into_any_element();
                };
                let text = key_text(&(
                    known.remote.id.to_string(),
                    entry.harness.clone(),
                    entry.id.clone(),
                ));
                let unread = self.seen.unread(&text, entry.updated_at.as_deref());
                let bright = unread || entry.open || entry.live;

                base.when(!bright, |row| row.text_color(palette.muted))
                    .child(live_icon(&text, &entry, palette, window, cx))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(unread, |title| title.font_semibold())
                            .child(SharedString::from(entry.label())),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .text_xs()
                            .text_color(palette.muted)
                            .child(SharedString::from(entry.folder())),
                    )
                    .when(unread, |row| {
                        row.child(
                            div()
                                .relative()
                                .flex_none()
                                .size_2()
                                .rounded_full()
                                .bg(palette.unread),
                        )
                    })
                    .into_any_element()
            }
        }
    }
}
