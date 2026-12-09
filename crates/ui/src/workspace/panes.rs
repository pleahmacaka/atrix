use atrix_client::SessionEntry;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, Context, DragMoveEvent, Entity, EntityId, Pixels, Point, SharedString,
    StyleRefinement, Subscription, Window, div, px,
};

use super::{Page, Workspace};
use crate::chat::{Chat, ChatEvent};
use crate::style::Palette;

const MIN_WIDTH: Pixels = px(320.);
const MIN_HEIGHT: Pixels = px(220.);
const MAX_COLUMNS: usize = 4;
const MAX_ROWS: usize = 3;
pub(super) const SIDEBAR_RANGE: (f32, f32) = (200., 480.);

pub(super) struct Pane {
    chat: Entity<Chat>,
    _subscription: Subscription,
}

#[derive(Clone)]
pub(super) struct DraggedSession {
    pub device: usize,
    pub entry: SessionEntry,
}

impl Render for DraggedSession {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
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
            .child(SharedString::from(self.entry.label()))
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
        let Some(pane) = self.new_pane(device, entry, window, cx) else {
            return;
        };

        let chat = pane.chat.clone();
        match self.active.and_then(|id| self.find_pane(id)) {
            Some((column, row)) => self.panes[column][row] = pane,
            None => self.panes = vec![vec![pane]],
        }
        self.show(Page::Chat(chat), cx);
        self.mark_open(cx);
    }

    fn remove_pane(&mut self, id: EntityId, cx: &mut Context<Self>) {
        let Some((column, row)) = self.find_pane(id) else {
            return;
        };
        self.panes[column].remove(row);
        if self.panes[column].is_empty() {
            self.panes.remove(column);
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
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let zone = self
            .drop_zone
            .filter(|(at, _)| *at == target && cx.has_active_drag())
            .map(|(_, zone)| zone);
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
            .children(zone.map(|zone| {
                let hint = div()
                    .absolute()
                    .m_1()
                    .rounded_lg()
                    .border_2()
                    .border_color(primary.opacity(0.7))
                    .bg(primary.opacity(0.12));
                match zone {
                    Zone::Left => hint.top_0().bottom_0().left_0().w_1_2(),
                    Zone::Right => hint.top_0().bottom_0().right_0().w_1_2(),
                    Zone::Top => hint.top_0().left_0().right_0().h_1_2(),
                    Zone::Bottom => hint.bottom_0().left_0().right_0().h_1_2(),
                    Zone::Center => hint.inset_0(),
                }
            }))
    }

    pub(super) fn render_panes(&self, cx: &mut Context<Self>) -> AnyElement {
        let shape = self
            .panes
            .iter()
            .map(|panes| panes.len().to_string())
            .collect::<Vec<_>>()
            .join("-");
        let primary = cx.theme().primary;
        let columns = self
            .panes
            .iter()
            .enumerate()
            .map(|(column, panes)| {
                let rows = panes
                    .iter()
                    .map(|pane| {
                        let chat = pane.chat.clone();
                        let id = chat.entity_id();
                        chat.update(cx, |chat, cx| chat.set_back(false, cx));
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
                            )
                            .when(self.active == Some(id), |body| {
                                body.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .border_1()
                                        .border_color(primary.opacity(0.35)),
                                )
                            })
                            .into_any_element();

                        resizable_panel()
                            .size_range(MIN_HEIGHT..Pixels::MAX)
                            .child(self.drop_target(Some(id), body, cx))
                    })
                    .collect::<Vec<_>>();

                resizable_panel().size_range(MIN_WIDTH..Pixels::MAX).child(
                    v_resizable(SharedString::from(format!("panes-{shape}-{column}")))
                        .children(rows),
                )
            })
            .collect::<Vec<_>>();

        h_resizable(SharedString::from(format!("panes-{shape}")))
            .children(columns)
            .into_any_element()
    }

    fn pane_chat(&self, id: EntityId) -> Option<Entity<Chat>> {
        self.find_pane(id)
            .map(|(column, row)| self.panes[column][row].chat.clone())
    }
}
