use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Entity, EntityId, MouseButton, SharedString, Window, div,
    px,
};

use super::{Page, Workspace};
use crate::chat::Chat;
use crate::motion;
use crate::settings::Settings;
use crate::style::Palette;

pub(super) fn tabbed(cx: &App) -> bool {
    Settings::get(cx).tabs
}

#[derive(Clone)]
struct DraggedTab {
    id: EntityId,
    title: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);

        motion::fade(
            div()
                .px_3()
                .py_1()
                .max_w(px(200.))
                .truncate()
                .rounded_lg()
                .border_1()
                .border_color(palette.border)
                .bg(palette.raised)
                .shadow_md()
                .text_sm()
                .text_color(palette.text)
                .child(self.title.clone()),
            "dragged-tab",
        )
    }
}

impl Workspace {
    pub(super) fn reopen_tab(
        &mut self,
        key: &(String, String, String),
        typing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !tabbed(cx) {
            self.tabs.clear();
            self.preview = None;
            return false;
        }
        if let Page::Chat(chat) = &self.page {
            let chat = chat.clone();
            self.remember_tab(&chat, cx);
        }
        let Some(chat) = (self.tabs.iter()).find(|chat| &chat.read(cx).key() == key) else {
            return false;
        };

        let pane = self.wrap(chat.clone(), window, cx);
        self.place(pane, typing, window, cx);

        true
    }

    pub(super) fn remember_tab(&mut self, chat: &Entity<Chat>, cx: &App) {
        let id = chat.entity_id();
        if tabbed(cx) && !self.tabs.iter().any(|tab| tab.entity_id() == id) {
            self.tabs.push(chat.clone());
        }
    }

    pub(super) fn preview_tab(&mut self, chat: &Entity<Chat>, cx: &App) {
        if !tabbed(cx) {
            return;
        }
        let id = chat.entity_id();
        let previewed = self
            .preview
            .and_then(|preview| self.tabs.iter().position(|tab| tab.entity_id() == preview));

        match previewed {
            Some(at) => self.tabs[at] = chat.clone(),
            None => self.tabs.push(chat.clone()),
        }
        self.preview = Some(id);
    }

    pub(super) fn pin_tab(&mut self, id: EntityId, cx: &mut Context<Self>) {
        if self.preview == Some(id) {
            self.preview = None;
            cx.notify();
        }
    }

    pub(super) fn pin_active(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.active {
            self.pin_tab(id, cx);
        }
    }

    pub(super) fn forget_tab(&mut self, id: EntityId) {
        self.tabs.retain(|tab| tab.entity_id() != id);
        if self.preview == Some(id) {
            self.preview = None;
        }
    }

    fn show_tab(&mut self, chat: Entity<Chat>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(shown) = self.pane_chat(chat.entity_id()) {
            self.activate(shown, true, window, cx);
            return;
        }

        let pane = self.wrap(chat, window, cx);
        self.place(pane, true, window, cx);
    }

    pub(super) fn jump_tab(&mut self, nth: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(chat) = self.tabs.get(nth).cloned() {
            self.show_tab(chat, window, cx);
        }
    }

    pub(super) fn close_tab(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.tabs.iter().position(|tab| tab.entity_id() == id) else {
            return;
        };
        self.tabs.remove(at);
        if self.preview == Some(id) {
            self.preview = None;
        }
        if self.pane_chat(id).is_none() {
            cx.notify();
            return;
        }

        let next = (self.tabs.get(at))
            .or_else(|| at.checked_sub(1).and_then(|at| self.tabs.get(at)))
            .cloned();
        match next {
            Some(chat) => {
                self.active = Some(id);
                self.show_tab(chat, window, cx);
            }
            None => self.remove_pane(id, window, cx),
        }
    }

    fn move_tab(&mut self, id: EntityId, onto: EntityId, cx: &mut Context<Self>) {
        let from = self.tabs.iter().position(|tab| tab.entity_id() == id);
        let to = self.tabs.iter().position(|tab| tab.entity_id() == onto);
        let (Some(from), Some(to)) = (from, to) else {
            return;
        };
        if from == to {
            return;
        }

        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.tab_moved = Some((id, Instant::now()));
        cx.notify();
    }

    pub(super) fn render_tabs(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let shown = tabbed(cx) && !self.tabs.is_empty();
        let bar = motion::presence("tab-bar", shown.then_some(()), window, cx);
        let items = (self.tabs.iter())
            .map(|chat| (chat.entity_id(), chat.clone()))
            .collect();
        let tabs = motion::presence_list("tabs", items, window, cx);
        let palette = Palette::of(cx);

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .children(bar.iter().map(|phase| {
                let strip =
                    h_flex()
                        .h_full()
                        .min_w_0()
                        .items_center()
                        .gap_1()
                        .children(tabs.iter().map(|phase| {
                            let tab = self.render_tab(&phase.value, &palette, window, cx);
                            motion::show(phase, tab).flex_shrink_1().min_w_0()
                        }));

                motion::show(phase, strip).h_full().min_w_0()
            }))
            .into_any_element()
    }

    fn render_tab(
        &self,
        chat: &Entity<Chat>,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = chat.entity_id();
        let on = matches!(self.page, Page::Chat(_))
            && self.active == Some(id)
            && self.pane_chat(id).is_some();
        let preview = self.preview == Some(id);
        let picked = chat.clone();
        let title = chat.read(cx).title();
        let moved = self
            .tab_moved
            .filter(|(moved, _)| *moved == id)
            .map(|(_, since)| since);
        let over = palette.selected;

        let tab = h_flex()
            .id(("tab", id.as_u64()))
            .occlude()
            .relative()
            .h_7()
            .pl_3()
            .pr_1()
            .gap_1()
            .min_w_0()
            .max_w(px(200.))
            .rounded_lg()
            .cursor_pointer()
            .text_sm()
            .text_color(if on { palette.text } else { palette.muted })
            .child(motion::highlight(
                ("tab-on", id.as_u64()),
                on,
                palette.selected,
            ))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(preview, |title| title.italic())
                    .child(title.clone()),
            )
            .child(
                Button::new(("tab-close", id.as_u64()))
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::X))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_tab(id, window, cx);
                    })),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| this.close_tab(id, window, cx)),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() >= 2 {
                    this.pin_tab(id, cx);
                }
                this.show_tab(picked.clone(), window, cx);
            }))
            .on_drag(
                DraggedTab {
                    id,
                    title: title.into(),
                },
                |drag, _, _, cx| cx.new(|_| drag.clone()),
            )
            .drag_over::<DraggedTab>(move |tab, _, _, _| tab.bg(over))
            .on_drop(cx.listener(move |this, drag: &DraggedTab, _, cx| {
                this.move_tab(drag.id, id, cx);
            }));

        motion::arrive(tab, moved, window, cx).into_any_element()
    }
}
