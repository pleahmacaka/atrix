use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use atrix_client::SessionEntry;
use gpui_kit::assets::IconName;
use gpui_kit::base::ResizeHandleRenderer;
use gpui_kit::component::InteractiveElementExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::resizable::{
    ResizableState, h_resizable, resizable_panel, resize_handle_appearance, v_resizable,
};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, AnyElement, App, Bounds, Context, DragMoveEvent, Entity, EntityId, Pixels, Point,
    SharedString, StyleRefinement, Subscription, Window, div, px, rems,
};

use super::{Page, Workspace, pip};
use crate::chat::{Chat, ChatEvent, Place};
use crate::motion;
use crate::style::Palette;

const MIN_WIDTH: Pixels = px(320.);
const MIN_HEIGHT: Pixels = px(220.);
const MAX_COLUMNS: usize = 4;
const MAX_ROWS: usize = 3;
const RECENT: usize = 6;
const SLIDE: Duration = Duration::from_millis(300);
pub(super) const SIDEBAR_RANGE: (f32, f32) = (200., 480.);

pub(super) struct Pane {
    chat: Entity<Chat>,
    born: Instant,
    slot: u64,
    _subscription: Subscription,
}

pub(super) struct Closing {
    column: usize,
    row: usize,
    alone: bool,
    pane: Pane,
    since: Instant,
}

#[derive(Clone, Default)]
struct Clock {
    token: Rc<Cell<u64>>,
    animating: Rc<Cell<bool>>,
}

#[derive(Default)]
struct Flow {
    anchors: Vec<EntityId>,
    closings: Vec<(usize, Instant)>,
    clock: Clock,
    sidebar: Option<(bool, Option<Instant>)>,
}

struct Column<'a> {
    cells: Vec<(&'a Pane, Option<Instant>)>,
    closing: Option<Instant>,
}

mod columns;

use columns::Shift;

#[derive(Clone)]
pub(super) struct DraggedSession {
    pub device: usize,
    pub entry: SessionEntry,
}

impl Render for DraggedSession {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        motion::fade(
            div()
                .px_3()
                .py_1p5()
                .rounded_lg()
                .border_1()
                .border_color(palette.border)
                .bg(palette.raised)
                .shadow_lg()
                .text_sm()
                .text_color(palette.text)
                .child(SharedString::from(self.entry.label())),
            "drag-preview",
        )
    }
}

#[derive(Clone)]
pub(super) struct SidebarEdge;

impl Render for SidebarEdge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Zone {
    Left,
    Right,
    Top,
    Bottom,
    Center,
}

impl Zone {
    fn at(bounds: Bounds<Pixels>, point: Point<Pixels>) -> Self {
        let x = (point.x - bounds.origin.x) / bounds.size.width;
        let y = (point.y - bounds.origin.y) / bounds.size.height;
        let nearest = [
            (x, Zone::Left),
            (1. - x, Zone::Right),
            (y, Zone::Top),
            (1. - y, Zone::Bottom),
        ]
        .into_iter()
        .min_by(|a, b| a.0.total_cmp(&b.0));

        match nearest {
            Some((distance, zone)) if distance < 0.25 => zone,
            _ => Zone::Center,
        }
    }
}

impl Workspace {
    pub(super) fn pane_count(&self) -> usize {
        self.panes.iter().map(Vec::len).sum()
    }

    pub(super) fn paned(&self) -> bool {
        self.pane_count() > 1 || !self.closing.is_empty()
    }

    pub(super) fn corner_pane(&self) -> Option<EntityId> {
        self.panes.last()?.first().map(|pane| pane.chat.entity_id())
    }

    fn find_pane(&self, id: EntityId) -> Option<(usize, usize)> {
        self.panes.iter().enumerate().find_map(|(column, panes)| {
            panes
                .iter()
                .position(|pane| pane.chat.entity_id() == id)
                .map(|row| (column, row))
        })
    }

    pub(super) fn pane_of(
        &self,
        key: &(String, String, String),
        cx: &Context<Self>,
    ) -> Option<Entity<Chat>> {
        self.panes
            .iter()
            .flatten()
            .find(|pane| &pane.chat.read(cx).key() == key)
            .map(|pane| pane.chat.clone())
    }

    fn new_pane(
        &mut self,
        device: usize,
        entry: SessionEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Pane> {
        let key = self.session_key(device, &entry)?;
        if pip::raise(&key, window.is_window_active(), cx) {
            return None;
        }
        let remote = self.devices.get(device)?.remote.clone();
        let chat = match self.recall(&key, cx) {
            Some(chat) => chat,
            None => {
                let birth = self.birth.take();
                cx.new(|cx| Chat::new(remote, entry, birth, false, window, cx))
            }
        };

        Some(self.wrap(chat, window, cx))
    }

    pub(super) fn wrap(
        &self,
        chat: Entity<Chat>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Pane {
        chat.update(cx, |chat, cx| {
            chat.wake(cx);
            chat.set_place(Place::Pane, cx);
        });
        let subscription =
            cx.subscribe_in(&chat, window, |this, chat, event, window, cx| match event {
                ChatEvent::Renamed => this.refresh(cx),
                ChatEvent::Titled => this.retitle(chat, cx),
                ChatEvent::Failed => {}
                ChatEvent::Back => this.remove_pane(chat.entity_id(), window, cx),
                ChatEvent::Closed => {
                    this.drop_chat(chat, window, cx);
                    this.refresh(cx);
                    cx.notify();
                }
                ChatEvent::PopOut => this.pop_out(chat.clone(), window, cx),
                ChatEvent::Sent => this.pin_tab(chat.entity_id(), cx),
            });

        Pane {
            slot: chat.entity_id().as_u64(),
            chat,
            born: Instant::now(),
            _subscription: subscription,
        }
    }

    pub(super) fn drop_chat(
        &mut self,
        chat: &Entity<Chat>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.forget_tab(chat.entity_id());
        self.remove_pane(chat.entity_id(), window, cx);
        self.recent.retain(|kept| kept != chat);
    }

    fn shelve(&mut self, chat: Entity<Chat>, window: &mut Window, cx: &mut Context<Self>) {
        chat.update(cx, |chat, cx| chat.rest(window, cx));
        self.recent.retain(|kept| *kept != chat);
        self.recent.insert(0, chat);
        self.recent.truncate(RECENT);
    }

    fn recall(
        &mut self,
        key: &(String, String, String),
        cx: &Context<Self>,
    ) -> Option<Entity<Chat>> {
        let at = (self.recent.iter()).position(|chat| &chat.read(cx).key() == key)?;
        let chat = self.recent.remove(at);

        (!chat.read(cx).failed()).then_some(chat)
    }

    pub(super) fn session_key(
        &self,
        device: usize,
        entry: &SessionEntry,
    ) -> Option<(String, String, String)> {
        let remote = &self.devices.get(device)?.remote;

        Some((
            remote.id.to_string(),
            entry.harness.clone(),
            entry.id.clone(),
        ))
    }

    pub(super) fn select(
        &mut self,
        device: usize,
        entry: SessionEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.session_key(device, &entry) else {
            return;
        };
        let typing = self.typing(window, cx);
        if let Some(chat) = self.pane_of(&key, cx) {
            self.activate(chat, typing, window, cx);
            return;
        }
        if self.reopen_tab(&key, typing, window, cx) {
            return;
        }
        if let Some(pane) = self.new_pane(device, entry, window, cx) {
            self.preview_tab(&pane.chat, cx);
            self.place(pane, typing, window, cx);
        }
    }

    pub(super) fn place(
        &mut self,
        mut pane: Pane,
        typing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chat = pane.chat.clone();
        match self.active.and_then(|id| self.find_pane(id)) {
            Some((column, row)) => {
                pane.slot = self.panes[column][row].slot;
                let old = std::mem::replace(&mut self.panes[column][row], pane);
                if old.chat != chat {
                    self.shelve(old.chat, window, cx);
                }
            }
            None => {
                let old = std::mem::replace(&mut self.panes, vec![vec![pane]]);
                for old in old.into_iter().flatten().filter(|old| old.chat != chat) {
                    self.shelve(old.chat, window, cx);
                }
            }
        }
        self.activate(chat, typing, window, cx);
        self.mark_open(cx);
    }

    fn typing(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.panes
            .iter()
            .flatten()
            .any(|pane| pane.chat.read(cx).composing(window, cx))
    }

    pub(super) fn activate(
        &mut self,
        chat: Entity<Chat>,
        typing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show(Page::Chat(chat.clone()), cx);
        if typing {
            chat.update(cx, |chat, cx| chat.focus(window, cx));
        }
    }

    pub(super) fn remove_pane(
        &mut self,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(chat) = self.pane_chat(id) {
            self.detach_pane(id, window, cx);
            self.shelve(chat, window, cx);
        }
    }

    pub(super) fn detach_pane(
        &mut self,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((column, row)) = self.find_pane(id) else {
            return;
        };
        let typing = self.typing(window, cx);
        let pane = self.panes[column].remove(row);
        let alone = self.panes[column].is_empty();
        if alone {
            self.panes.remove(column);
        }
        let paned = matches!(self.page, Page::Chat(_)) && !self.panes.is_empty();
        if paned && !cx.reduce_motion() {
            self.closing.push(Closing {
                column,
                row,
                alone,
                pane,
                since: Instant::now(),
            });
        }
        if self.active != Some(id) {
            cx.notify();
            return;
        }

        match self.panes.first().and_then(|panes| panes.first()) {
            Some(pane) => {
                let chat = pane.chat.clone();
                self.activate(chat, typing, window, cx);
            }
            None => {
                self.active = None;
                self.show(Page::Home, cx);
            }
        }
    }

    pub(super) fn expire_panes(&mut self, window: &mut Window, reduce: bool) {
        let over = |since: Instant| reduce || since.elapsed() >= motion::EXIT;
        self.closing.retain(|closing| !over(closing.since));
        if !self.closing.is_empty() {
            window.request_animation_frame();
        }
    }

    fn allowed(&self, zone: Zone, target: Option<EntityId>) -> Zone {
        let Some((column, _)) = target.and_then(|id| self.find_pane(id)) else {
            return Zone::Center;
        };
        let full = match zone {
            Zone::Left | Zone::Right => self.panes.len() >= MAX_COLUMNS,
            Zone::Top | Zone::Bottom => self.panes[column].len() >= MAX_ROWS,
            Zone::Center => false,
        };

        if full { Zone::Center } else { zone }
    }

    fn hover_drop(
        &mut self,
        target: Option<EntityId>,
        event: &DragMoveEvent<DraggedSession>,
        cx: &mut Context<Self>,
    ) {
        let point = event.event.position;
        let next = event
            .bounds
            .contains(&point)
            .then(|| (target, self.allowed(Zone::at(event.bounds, point), target)));

        match next {
            Some(next) if self.drop_zone != Some(next) => {
                self.drop_zone = Some(next);
                cx.notify();
            }
            None if self.drop_zone.is_some_and(|(at, _)| at == target) => {
                self.drop_zone = None;
                cx.notify();
            }
            _ => {}
        }
    }

    fn drop_session(
        &mut self,
        drag: &DraggedSession,
        target: Option<EntityId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let zone = match self.drop_zone.take() {
            Some((at, zone)) if at == target => zone,
            _ => Zone::Center,
        };
        let open = self
            .session_key(drag.device, &drag.entry)
            .and_then(|key| self.pane_of(&key, cx));
        let place = target.and_then(|id| self.find_pane(id));

        let (Some((column, row)), None, false) = (place, open, zone == Zone::Center) else {
            if target.is_some() {
                self.active = target;
            }
            self.select(drag.device, drag.entry.clone(), window, cx);
            return;
        };
        let Some(pane) = self.new_pane(drag.device, drag.entry.clone(), window, cx) else {
            return;
        };

        let chat = pane.chat.clone();
        let typing = self.typing(window, cx);
        match zone {
            Zone::Left => self.panes.insert(column, vec![pane]),
            Zone::Right => self.panes.insert(column + 1, vec![pane]),
            Zone::Top => self.panes[column].insert(row, pane),
            Zone::Bottom | Zone::Center => self.panes[column].insert(row + 1, pane),
        }
        self.activate(chat, typing, window, cx);
        self.mark_open(cx);
    }

    pub(super) fn drop_target(
        &self,
        target: Option<EntityId>,
        content: AnyElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let zone = self
            .drop_zone
            .filter(|(at, _)| *at == target && cx.has_active_drag())
            .map(|(_, zone)| zone);
        let hints = motion::presence(
            ("drop-hint", target.map_or(0, EntityId::as_u64)),
            zone,
            window,
            cx,
        );
        let primary = cx.theme().primary;

        div()
            .relative()
            .size_full()
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedSession>, _, cx| {
                    this.hover_drop(target, event, cx);
                }),
            )
            .on_drop(cx.listener(move |this, drag: &DraggedSession, window, cx| {
                this.drop_session(drag, target, window, cx);
            }))
            .child(content)
            .children(hints.into_iter().map(|phase| {
                let hint = div()
                    .absolute()
                    .m_1()
                    .rounded_lg()
                    .border_2()
                    .border_color(primary.opacity(0.7))
                    .bg(primary.opacity(0.12))
                    .opacity(phase.level);
                match phase.value {
                    Zone::Left => hint.top_0().bottom_0().left_0().w_1_2(),
                    Zone::Right => hint.top_0().bottom_0().right_0().w_1_2(),
                    Zone::Top => hint.top_0().left_0().right_0().h_1_2(),
                    Zone::Bottom => hint.bottom_0().left_0().right_0().h_1_2(),
                    Zone::Center => hint.inset_0(),
                }
            }))
    }

    fn render_pane(
        &self,
        pane: &Pane,
        leaving: Option<Instant>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chat = pane.chat.clone();
        let id = chat.entity_id();
        let primary = cx.theme().primary;
        let now = Instant::now();
        let reduce = cx.reduce_motion();
        let shared = self.paned();
        chat.update(cx, |chat, cx| {
            chat.set_back(false, cx);
            chat.set_shared(shared, cx);
        });

        let corner = crate::chrome::corner(cx);
        let edge = match corner.pane == Some(id) {
            true => f32::from(corner.inset) + 4.,
            false => 4.,
        };
        let content = div()
            .size_full()
            .relative()
            .child(chat.cached(StyleRefinement::default().size_full()))
            .child(
                div().occlude().absolute().top_1p5().right(px(edge)).child(
                    Button::new(("close-pane", id.as_u64()))
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::X))
                        .tooltip("Close pane")
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.remove_pane(id, window, cx);
                        })),
                ),
            );
        let shown = motion::level(pane.born, false, now, reduce);
        let veil = (shown < 1.).then(|| {
            window.request_animation_frame();
            div()
                .absolute()
                .inset_0()
                .bg(Palette::of(cx).panel)
                .opacity(1. - shown)
        });
        let border = div()
            .absolute()
            .inset_0()
            .rounded_xl()
            .border_1()
            .border_color(primary.opacity(0.35))
            .with_spring(
                ("active-pane", id.as_u64()),
                motion::spring(self.active == Some(id)),
                |border, phase| border.opacity(phase.0.clamp(0., 1.)),
            );

        let body = h_flex()
            .size_full()
            .relative()
            .capture_any_mouse_down(cx.listener(move |this, _, window, cx| {
                if this.active != Some(id)
                    && let Some(chat) = this.pane_chat(id)
                {
                    let typing = this.typing(window, cx);
                    this.activate(chat, typing, window, cx);
                }
            }))
            .child(content)
            .children(veil)
            .child(border)
            .into_any_element();

        let cell = self.drop_target(Some(id), body, window, cx);
        match leaving {
            Some(since) => cell
                .opacity(motion::level(since, true, now, reduce))
                .child(div().absolute().inset_0().occlude())
                .into_any_element(),
            None => cell.into_any_element(),
        }
    }

    fn sidebar_moved(&self, flow: &Entity<Flow>, cx: &mut Context<Self>) -> bool {
        let known = flow.read(cx).sidebar;
        if let Some((open, since)) = known
            && open == self.sidebar
        {
            return since.is_some_and(|since| since.elapsed() < SLIDE);
        }
        let since = known.map(|_| Instant::now());
        flow.update(cx, |flow, _| flow.sidebar = Some((self.sidebar, since)));

        since.is_some()
    }

    fn stage_width(&self, window: &Window) -> Pixels {
        let side = if self.sidebar {
            self.sidebar_width
        } else {
            super::rail::RAIL
        };

        window.viewport_size().width - px(side) - window.rem_size() * 0.375 - px(2.)
    }

    pub(super) fn render_panes(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut columns: Vec<Column> = self
            .panes
            .iter()
            .map(|panes| Column {
                cells: panes.iter().map(|pane| (pane, None)).collect(),
                closing: None,
            })
            .collect();
        for closing in self.closing.iter().rev() {
            let cell = (&closing.pane, Some(closing.since));
            if closing.alone {
                columns.insert(
                    closing.column.min(columns.len()),
                    Column {
                        cells: vec![cell],
                        closing: Some(closing.since),
                    },
                );
            } else if let Some(column) = columns.get_mut(closing.column) {
                column
                    .cells
                    .insert(closing.row.min(column.cells.len()), cell);
            }
        }

        let id = SharedString::from("panes-columns");
        let state = group(&id, window, cx);
        let flow = window.use_keyed_state(SharedString::from("panes-columns/flow"), cx, |_, _| {
            Flow::default()
        });
        let anchors: Vec<EntityId> = columns
            .iter()
            .map(|column| column.cells[0].0.chat.entity_id())
            .collect();
        let closings: Vec<(usize, Instant)> = columns
            .iter()
            .enumerate()
            .filter_map(|(ix, column)| column.closing.map(|since| (ix, since)))
            .collect();
        let prev_anchors = flow.read(cx).anchors.clone();
        let prev_closings = flow.read(cx).closings.clone();
        let clock = flow.read(cx).clock.clone();
        let container = state.read(cx).container_size();

        Shift {
            state: &state,
            prev_anchors: &prev_anchors,
            prev_closings: &prev_closings,
            anchors: &anchors,
            closings: &closings,
            container,
            clock: &clock,
        }
        .run(window, cx);

        if prev_anchors != anchors || prev_closings != closings {
            flow.update(cx, |flow, _| {
                flow.anchors = anchors;
                flow.closings = closings;
            });
        }

        let free = clock.animating.get();
        let live = columns.iter().filter(|column| column.closing.is_none());
        let count = live.count().max(1) as f32;
        let sliding = self.sidebar_moved(&flow, cx);
        let fit = if free && container > px(0.) {
            Some(container / count)
        } else {
            (sliding && columns.len() == 1).then(|| self.stage_width(window))
        };
        for (pane, _) in columns
            .iter()
            .filter(|column| column.closing.is_none())
            .flat_map(|column| &column.cells)
        {
            pane.chat.update(cx, |chat, cx| chat.fit(fit, cx));
        }

        let panels = columns
            .into_iter()
            .map(|column| {
                let slot = column.cells[0].0.slot;
                let count = column.cells.len();
                let rows = column
                    .cells
                    .into_iter()
                    .map(|(pane, leaving)| {
                        let body = self.render_pane(pane, leaving, window, cx);

                        resizable_panel()
                            .size_range(MIN_HEIGHT..Pixels::MAX)
                            .flex_basis(px(0.))
                            .child(body)
                    })
                    .collect::<Vec<_>>();

                let sizes = SharedString::from(format!("panes-{slot}-{count}"));
                let state = group(&sizes, window, cx);
                let range = if free || column.closing.is_some() {
                    px(0.)..Pixels::MAX
                } else {
                    MIN_WIDTH..Pixels::MAX
                };

                resizable_panel()
                    .size_range(range)
                    .flex_basis(px(0.))
                    .child(
                        v_resizable(("panes", slot))
                            .with_state(&state)
                            .with_handle_appearance(resettable(state))
                            .children(rows),
                    )
            })
            .collect::<Vec<_>>();

        h_resizable(id)
            .with_state(&state)
            .with_handle_appearance(resettable(state))
            .children(panels)
            .into_any_element()
    }

    pub(super) fn render_shared_composer(
        &self,
        page: &Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Page::Chat(chat) = page else {
            return None;
        };
        let current = self.paned().then(|| ((), chat.clone()));
        let phases = motion::presence_by("shared-composer", current, window, cx);
        if phases.is_empty() {
            return None;
        }

        let dock = motion::dock(phases, |chat| {
            let id = chat.entity_id().as_u64();
            window.with_id(("shared-composer", id), |window| {
                chat.update(cx, |chat, cx| chat.render_shared_composer(window, cx))
            })
        });

        Some(
            div()
                .w_full()
                .max_w(rems(47.))
                .mx_auto()
                .flex_none()
                .pt_2()
                .pb_2()
                .child(dock)
                .into_any_element(),
        )
    }

    pub(super) fn split_keys(&self, cx: &App) -> Vec<String> {
        if !self.paned() {
            return Vec::new();
        }

        (self.panes.iter().flatten())
            .map(|pane| super::sessions::key_text(&pane.chat.read(cx).key()))
            .collect()
    }

    pub(super) fn pane_chat(&self, id: EntityId) -> Option<Entity<Chat>> {
        self.find_pane(id)
            .map(|(column, row)| self.panes[column][row].chat.clone())
    }

    fn active_pane(&self) -> Option<(usize, usize)> {
        match self.page {
            Page::Chat(_) => self.active.and_then(|id| self.find_pane(id)),
            _ => None,
        }
    }

    pub(super) fn move_focus(
        &mut self,
        toward: Toward,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((column, row)) = self.active_pane() else {
            cx.propagate();
            return;
        };

        let target = match toward {
            Toward::Left => column.checked_sub(1).map(|column| (column, row)),
            Toward::Right => Some((column + 1, row)),
            Toward::Up => row.checked_sub(1).map(|row| (column, row)),
            Toward::Down => Some((column, row + 1)),
        };
        let chat = target.and_then(|(column, row)| {
            let cells = self.panes.get(column)?;
            cells.get(row.min(cells.len().saturating_sub(1)))
        });
        match chat.map(|pane| pane.chat.clone()) {
            Some(chat) => self.activate(chat, true, window, cx),
            None => cx.propagate(),
        }
    }

    pub(super) fn cycle_pane(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let chats: Vec<Entity<Chat>> = self
            .panes
            .iter()
            .flatten()
            .map(|pane| pane.chat.clone())
            .collect();
        if chats.len() < 2 || self.active_pane().is_none() {
            cx.propagate();
            return;
        }

        let at = self
            .active
            .and_then(|id| chats.iter().position(|chat| chat.entity_id() == id))
            .unwrap_or(0);
        let next = (at as isize + step).rem_euclid(chats.len() as isize) as usize;
        self.activate(chats[next].clone(), true, window, cx);
    }

    pub(super) fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.active.filter(|id| {
            super::tabs::tabbed(cx) && self.tabs.iter().any(|tab| tab.entity_id() == *id)
        }) {
            self.close_tab(id, window, cx);
            return;
        }
        let Some(id) = self.active.filter(|_| self.active_pane().is_some()) else {
            cx.propagate();
            return;
        };

        self.remove_pane(id, window, cx);
        if let Page::Chat(chat) = self.page.clone() {
            chat.update(cx, |chat, cx| chat.focus(window, cx));
        }
    }

    pub(super) fn split_right(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((column, _)) = self.active_pane() else {
            cx.propagate();
            return;
        };
        if self.panes.len() >= MAX_COLUMNS {
            return;
        }

        let fresh = self
            .listed_sessions(cx)
            .into_iter()
            .find(|(device, entry)| {
                self.session_key(*device, entry)
                    .is_some_and(|key| self.pane_of(&key, cx).is_none() && !pip::popped(&key, cx))
            });
        let Some((device, entry)) = fresh else {
            return;
        };
        let Some(pane) = self.new_pane(device, entry, window, cx) else {
            return;
        };

        let chat = pane.chat.clone();
        self.panes.insert(column + 1, vec![pane]);
        self.activate(chat, true, window, cx);
        self.mark_open(cx);
    }
}

#[derive(Clone, Copy)]
pub(super) enum Toward {
    Left,
    Right,
    Up,
    Down,
}

fn group(
    id: &SharedString,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Entity<ResizableState> {
    window.use_keyed_state(SharedString::from(format!("{id}/sizes")), cx, |_, _| {
        ResizableState::default()
    })
}

fn resettable(state: Entity<ResizableState>) -> ResizeHandleRenderer {
    let line = resize_handle_appearance();

    Rc::new(move |handle, window, cx| {
        let drawn = line(handle, window, cx)?;
        let state = state.clone();
        let across = handle.axis() == gpui_kit::Axis::Horizontal;

        Some(
            div()
                .id("reset")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .when(across, |band| band.cursor_col_resize())
                .when(!across, |band| band.cursor_row_resize())
                .child(drawn)
                .on_double_click(move |_, window, cx| even(&state, window, cx))
                .into_any_element(),
        )
    })
}

fn even(state: &Entity<ResizableState>, window: &mut Window, cx: &mut gpui_kit::App) {
    let from = state.read(cx).sizes().clone();
    if from.len() < 2 {
        return;
    }
    let total = from.iter().fold(px(0.), |sum, size| sum + *size);
    let target = total / from.len() as f32;
    let reduce = cx.reduce_motion();
    let state = state.clone();

    motion::tween(
        window,
        Instant::now(),
        motion::ENTER,
        reduce,
        move |eased, window, cx| {
            state.update(cx, |state, cx| {
                for (ix, size) in from.iter().enumerate().take(from.len() - 1) {
                    state.resize_panel(ix, *size + (target - *size) * eased, window, cx);
                }
            });

            true
        },
    );
}
