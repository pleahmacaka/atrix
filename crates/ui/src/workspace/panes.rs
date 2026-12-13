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
    AnimationExt, AnyElement, Bounds, Context, DragMoveEvent, Entity, EntityId, Pixels, Point,
    SharedString, StyleRefinement, Subscription, Window, div, px,
};

use super::{Page, Workspace};
use crate::chat::{Chat, ChatEvent};
use crate::motion;
use crate::style::Palette;

const MIN_WIDTH: Pixels = px(320.);
const MIN_HEIGHT: Pixels = px(220.);
const MAX_COLUMNS: usize = 4;
const MAX_ROWS: usize = 3;
pub(super) const SIDEBAR_RANGE: (f32, f32) = (200., 480.);

pub(super) struct Pane {
    chat: Entity<Chat>,
    born: Instant,
    replaced: Option<(Entity<Chat>, Instant)>,
    _subscription: Subscription,
}

pub(super) struct Closing {
    column: usize,
    row: usize,
    alone: bool,
    pane: Pane,
    since: Instant,
}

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
        &self,
        device: usize,
        entry: SessionEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Pane> {
        let remote = self.devices.get(device)?.remote.clone();
        let chat = cx.new(|cx| Chat::new(remote, entry, window, cx));
        let subscription = cx.subscribe(&chat, |this, chat, event, cx| {
            this.remove_pane(chat.entity_id(), cx);
            if let ChatEvent::Closed = event {
                this.refresh(cx);
            }
        });

        Some(Pane {
            chat,
            born: Instant::now(),
            replaced: None,
            _subscription: subscription,
        })
    }

    fn session_key(&self, device: usize, entry: &SessionEntry) -> Option<(String, String, String)> {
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
        if let Some(chat) = self.pane_of(&key, cx) {
            self.show(Page::Chat(chat), cx);
            return;
        }
        let Some(mut pane) = self.new_pane(device, entry, window, cx) else {
            return;
        };

        let chat = pane.chat.clone();
        let split = self.pane_count() > 1 && !cx.reduce_motion();
        match self.active.and_then(|id| self.find_pane(id)) {
            Some((column, row)) => {
                if split {
                    pane.replaced = Some((self.panes[column][row].chat.clone(), Instant::now()));
                }
                self.panes[column][row] = pane;
            }
            None => self.panes = vec![vec![pane]],
        }
        self.show(Page::Chat(chat), cx);
        self.mark_open(cx);
    }

    fn remove_pane(&mut self, id: EntityId, cx: &mut Context<Self>) {
        let Some((column, row)) = self.find_pane(id) else {
            return;
        };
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
                self.show(Page::Chat(chat), cx);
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
        for pane in self.panes.iter_mut().flatten() {
            if pane
                .replaced
                .as_ref()
                .is_some_and(|(_, since)| over(*since))
            {
                pane.replaced = None;
            }
        }

        let fading = self
            .panes
            .iter()
            .flatten()
            .any(|pane| pane.replaced.is_some());
        if !self.closing.is_empty() || fading {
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
        match zone {
            Zone::Left => self.panes.insert(column, vec![pane]),
            Zone::Right => self.panes.insert(column + 1, vec![pane]),
            Zone::Top => self.panes[column].insert(row, pane),
            Zone::Bottom | Zone::Center => self.panes[column].insert(row + 1, pane),
        }
        self.show(Page::Chat(chat), cx);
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
        chat.update(cx, |chat, cx| chat.set_back(false, cx));

        let content = div()
            .size_full()
            .relative()
            .child(chat.cached(StyleRefinement::default().size_full()))
            .child(
                div().absolute().top_2().right_2().child(
                    Button::new(("close-pane", id.as_u64()))
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::X))
                        .tooltip("Close pane")
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_pane(id, cx);
                        })),
                ),
            );
        let content = motion::arrive(content, Some(pane.born), window, cx);
        let replaced = pane.replaced.as_ref().map(|(old, since)| {
            div()
                .absolute()
                .inset_0()
                .opacity(motion::level(*since, true, now, reduce))
                .child(old.clone().cached(StyleRefinement::default().size_full()))
        });
        let border = div()
            .absolute()
            .inset_0()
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
            .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                if this.active != Some(id)
                    && let Some(chat) = this.pane_chat(id)
                {
                    this.show(Page::Chat(chat), cx);
                }
            }))
            .child(content)
            .children(replaced)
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

    pub(super) fn render_panes(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut columns: Vec<Vec<(&Pane, Option<Instant>)>> = self
            .panes
            .iter()
            .map(|panes| panes.iter().map(|pane| (pane, None)).collect())
            .collect();
        for closing in self.closing.iter().rev() {
            let cell = (&closing.pane, Some(closing.since));
            if closing.alone {
                columns.insert(closing.column.min(columns.len()), vec![cell]);
            } else if let Some(cells) = columns.get_mut(closing.column) {
                cells.insert(closing.row.min(cells.len()), cell);
            }
        }
        let shape = columns
            .iter()
            .map(|cells| cells.len().to_string())
            .collect::<Vec<_>>()
            .join("-");

        let columns = columns
            .into_iter()
            .enumerate()
            .map(|(column, cells)| {
                let rows = cells
                    .into_iter()
                    .map(|(pane, leaving)| {
                        let body = self.render_pane(pane, leaving, window, cx);

                        resizable_panel()
                            .size_range(MIN_HEIGHT..Pixels::MAX)
                            .child(body)
                    })
                    .collect::<Vec<_>>();

                let id = SharedString::from(format!("panes-{shape}-{column}"));
                let state = group(&id, window, cx);

                resizable_panel().size_range(MIN_WIDTH..Pixels::MAX).child(
                    v_resizable(id)
                        .with_state(&state)
                        .with_handle_appearance(resettable(state))
                        .children(rows),
                )
            })
            .collect::<Vec<_>>();

        let id = SharedString::from(format!("panes-{shape}"));
        let state = group(&id, window, cx);

        h_resizable(id)
            .with_state(&state)
            .with_handle_appearance(resettable(state))
            .children(columns)
            .into_any_element()
    }

    fn pane_chat(&self, id: EntityId) -> Option<Entity<Chat>> {
        self.find_pane(id)
            .map(|(column, row)| self.panes[column][row].chat.clone())
    }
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

    window
        .spawn(cx, async move |cx| {
            let start = Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let t = if reduce {
                    1.
                } else {
                    (start.elapsed().as_secs_f32() / motion::ENTER.as_secs_f32()).min(1.)
                };
                let eased = 1. - (1. - t).powi(3);
                let applied = cx.update(|window, cx| {
                    state.update(cx, |state, cx| {
                        for (ix, size) in from.iter().enumerate().take(from.len() - 1) {
                            state.resize_panel(ix, *size + (target - *size) * eased, window, cx);
                        }
                    })
                });
                if applied.is_err() || t >= 1. {
                    break;
                }
            }
        })
        .detach();
}
