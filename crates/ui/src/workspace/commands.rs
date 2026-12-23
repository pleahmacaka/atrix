use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use atrix_client::SessionEntry;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::{ActiveTheme, Icon, StyledExt, ThemeStyled, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, Global, ListSizingBehavior, Pixels,
    SharedString, Subscription, UniformListScrollHandle, WeakEntity, Window, anchored, deferred,
    div, hsla, point, px,
};

use super::devices::{Listing, Listings};
use super::roll::roll;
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
    lines: RefCell<Option<(LinesKey, Lines)>>,
    list: UniformListScrollHandle,
}

type Lines = Rc<Vec<(SharedString, Line)>>;

#[derive(PartialEq)]
struct LinesKey {
    query: String,
    wide: bool,
    seen: u64,
    devices: Listings,
    channels: Rc<HashSet<String>>,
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
            lines: RefCell::new(None),
            list: UniformListScrollHandle::new(),
        };

        (commands, subscription)
    }

    fn view(&self) -> (Pixels, Pixels) {
        let list = self.list.0.borrow();

        (
            -list.base_handle.offset().y,
            list.base_handle.bounds().size.height,
        )
    }

    // Smooth owns another handle that stays at 0 for this list, so its glide takes a distance
    fn glide(&self, top: Pixels, scroll: &Smooth) {
        scroll.glide(top - self.view().0);
    }
}

struct Searching(FocusHandle);

impl Global for Searching {}

pub(crate) fn searching(window: &Window, cx: &App) -> bool {
    cx.try_global::<Searching>()
        .is_some_and(|searching| searching.0.contains_focused(window, cx))
}

#[derive(Clone)]
enum Target {
    Quick(usize),
    Session(usize, SessionEntry),
}

enum Line {
    Label(SharedString),
    Row {
        row: usize,
        target: Target,
        unread: bool,
    },
}

impl Line {
    fn height(&self) -> f32 {
        match self {
            Self::Label(_) => LABEL,
            Self::Row { .. } => ROW,
        }
    }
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

    fn lines(&self, cx: &App) -> Lines {
        let query = self.commands.input.read(cx).value().trim().to_lowercase();
        let key = LinesKey {
            query: query.clone(),
            wide: self.commands.wide,
            seen: self.seen.revision(),
            devices: self.listings(),
            channels: super::channels::known(cx),
        };
        let mut cache = self.commands.lines.borrow_mut();
        if let Some((known, lines)) = cache.as_ref()
            && *known == key
        {
            return lines.clone();
        }

        let lines = Rc::new(self.build_lines(&query, cx));
        *cache = Some((key, lines.clone()));

        lines
    }

    fn build_lines(&self, query: &str, cx: &App) -> Vec<(SharedString, Line)> {
        let hit = |texts: &[&str]| texts.iter().any(|text| text.to_lowercase().contains(query));
        let mut lines = Vec::new();
        let mut row = 0;

        for (index, (icon, label)) in QUICK_ACTIONS.iter().enumerate() {
            let shown = self.commands.wide || *icon != IconName::PanelLeft;
            if shown && hit(&[label]) {
                let line = Line::Row {
                    row,
                    target: Target::Quick(index),
                    unread: false,
                };
                lines.push((format!("quick/{index}").into(), line));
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
            let id = device.remote.id.to_string();
            let found: Vec<_> = sessions
                .iter()
                .filter(|entry| {
                    !super::channels::is_channel(entry, cx)
                        && hit(&[&entry.label(), &entry.folder(), name])
                })
                .collect();
            if named && !found.is_empty() {
                let label = Line::Label(name.to_owned().into());
                lines.push((format!("device/{id}").into(), label));
            }
            for entry in found {
                let key = key_text(&(id.clone(), entry.harness.clone(), entry.id.clone()));
                let line = Line::Row {
                    row,
                    target: Target::Session(index, entry.clone()),
                    unread: self.seen.unread(&key, entry.updated_at.as_deref()),
                };
                lines.push((key.into(), line));
                row += 1;
            }
        }

        lines
    }

    fn row_count(lines: &[(SharedString, Line)]) -> usize {
        lines
            .iter()
            .filter(|(_, line)| matches!(line, Line::Row { .. }))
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
        for (_, line) in lines.iter() {
            match line {
                Line::Label(_) => {
                    head = top;
                    top += LABEL;
                }
                Line::Row { row, .. } if *row == active => break,
                Line::Row { .. } => {
                    top += ROW;
                    head = top;
                }
            }
        }

        let (seen, view) = self.commands.view();
        let target = seen.max(px(top + ROW) - view).min(px(head));
        self.commands.glide(target, scroll);
        cx.notify();
    }

    fn confirm_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.commands.active;
        let target = self.lines(cx).iter().find_map(|(_, line)| match line {
            Line::Row { row, target, .. } if *row == active => Some(target.clone()),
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
            _ => self.toggle_sidebar(cx),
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
            self.commands.glide(px(0.), &scroll);
        }
        let lines = self.lines(cx);
        let count = Self::row_count(&lines);
        self.commands.active = self.commands.active.min(count.saturating_sub(1));

        let items = (lines.iter().enumerate())
            .map(|(at, (key, _))| (key.clone(), (lines.clone(), at)))
            .collect();
        let rows = motion::presence_list("commands-lines", items, window, cx);
        let active = self.commands.active;
        let view = cx.entity().downgrade();
        let empty = motion::presence("commands-empty", (count == 0).then_some(()), window, cx);
        let list = roll(
            "commands-list",
            rows,
            px(0.),
            |(lines, at)| px(lines.get(*at).map_or(0., |(_, line)| line.height())),
            window,
            move |phase, _, _| {
                let (lines, at) = phase.value.clone();
                let row = CommandLine {
                    lines,
                    at,
                    active: (!phase.leaving).then_some(active),
                    view: view.clone(),
                };

                row.into_any_element()
            },
        )
        .with_sizing_behavior(ListSizingBehavior::Infer)
        .track_scroll(&self.commands.list)
        .w_full()
        .max_h(px(room.clamp(ROW, LIST)));
        let handle = self.commands.list.0.borrow().base_handle.clone();
        let list = smooth::scroll(SCROLL, handle, list, window, cx).surface(cx.theme().popover);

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
}

#[derive(IntoElement)]
struct CommandLine {
    lines: Lines,
    at: usize,
    active: Option<usize>,
    view: WeakEntity<Workspace>,
}

impl RenderOnce for CommandLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let Some((key, line)) = self.lines.get(self.at) else {
            return div().into_any_element();
        };
        let (row, target, unread) = match line {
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
            Line::Row {
                row,
                target,
                unread,
            } => (*row, target, *unread),
        };
        let id = |part: &str| SharedString::from(format!("{part}/{key}"));
        let on = self.active == Some(row);
        let (hovering, clicked) = (self.view.clone(), self.view);
        let chosen = target.clone();

        let base = h_flex()
            .id(id("command"))
            .relative()
            .flex_none()
            .h(px(ROW))
            .px(px(INDENT))
            .gap_3()
            .items_center()
            .rounded_lg()
            .cursor_pointer()
            .child(motion::highlight(id("command-hot"), on, palette.hover))
            .on_hover(move |hovered, _, cx| {
                if !*hovered {
                    return;
                }
                let _ = hovering.update(cx, |this, cx| {
                    if this.commands.active != row {
                        this.commands.active = row;
                        cx.notify();
                    }
                });
            })
            .on_click(move |_, window, cx| {
                let chosen = chosen.clone();
                let _ = clicked.update(cx, |this, cx| this.run_target(chosen, window, cx));
            });

        match target {
            Target::Quick(index) => {
                let Some((icon, label)) = QUICK_ACTIONS.get(*index).copied() else {
                    return base.into_any_element();
                };
                let mark = h_flex()
                    .relative()
                    .flex_none()
                    .size_5()
                    .justify_center()
                    .child(Icon::new(icon).text_color(palette.muted));

                base.child(mark)
                    .child(div().relative().child(label))
                    .into_any_element()
            }
            Target::Session(_, entry) => {
                let bright = unread || entry.open || entry.live;

                base.when(!bright, |row| row.text_color(palette.muted))
                    .child(live_icon(key, entry, &palette, window, cx))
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
