use gpui_kit::component::WindowExt;
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Focusable, KeyDownEvent, Window, px};

use super::panes::Toward;
use super::{MOBILE, Page, Section, WIDE, Workspace};
use crate::settings::{MAX_SCALE, MIN_SCALE, Settings};
use crate::{
    ClosePane, Find, FocusDown, FocusLeft, FocusRight, FocusUp, Jump1, Jump2, Jump3, Jump4, Jump5,
    Jump6, Jump7, Jump8, Jump9, NextPane, OpenSettings, PreviousPane, ResetZoom, SplitPane,
    ToggleFullscreen, ToggleSidebar, ZoomIn, ZoomOut,
};

const ZOOM_STEP: f32 = 0.1;

impl Workspace {
    pub(super) fn keys(&self, root: Div, cx: &mut Context<Self>) -> Div {
        let toward = |toward: Toward| {
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.move_focus(toward, window, cx)
            }
        };
        let left = toward(Toward::Left);
        let right = toward(Toward::Right);
        let up = toward(Toward::Up);
        let down = toward(Toward::Down);

        root.on_action(cx.listener(|this, _: &Find, window, cx| this.find(window, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| this.open_settings(cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .on_action(cx.listener(|this, _: &ClosePane, window, cx| this.close_active(window, cx)))
            .on_action(cx.listener(|this, _: &SplitPane, window, cx| this.split_right(window, cx)))
            .on_action(cx.listener(|this, _: &NextPane, window, cx| this.cycle_pane(1, window, cx)))
            .on_action(
                cx.listener(|this, _: &PreviousPane, window, cx| this.cycle_pane(-1, window, cx)),
            )
            .on_action(cx.listener(move |this, _: &FocusLeft, window, cx| left(this, window, cx)))
            .on_action(cx.listener(move |this, _: &FocusRight, window, cx| right(this, window, cx)))
            .on_action(cx.listener(move |this, _: &FocusUp, window, cx| up(this, window, cx)))
            .on_action(cx.listener(move |this, _: &FocusDown, window, cx| down(this, window, cx)))
            .on_action(cx.listener(|this, _: &Jump1, window, cx| this.jump(0, window, cx)))
            .on_action(cx.listener(|this, _: &Jump2, window, cx| this.jump(1, window, cx)))
            .on_action(cx.listener(|this, _: &Jump3, window, cx| this.jump(2, window, cx)))
            .on_action(cx.listener(|this, _: &Jump4, window, cx| this.jump(3, window, cx)))
            .on_action(cx.listener(|this, _: &Jump5, window, cx| this.jump(4, window, cx)))
            .on_action(cx.listener(|this, _: &Jump6, window, cx| this.jump(5, window, cx)))
            .on_action(cx.listener(|this, _: &Jump7, window, cx| this.jump(6, window, cx)))
            .on_action(cx.listener(|this, _: &Jump8, window, cx| this.jump(7, window, cx)))
            .on_action(cx.listener(|this, _: &Jump9, window, cx| this.jump(8, window, cx)))
            .on_action(
                cx.listener(|this, _: &ZoomIn, window, cx| this.zoom(Some(ZOOM_STEP), window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ZoomOut, window, cx| {
                    this.zoom(Some(-ZOOM_STEP), window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ResetZoom, window, cx| this.zoom(None, window, cx)))
            .on_action(cx.listener(|_, _: &ToggleFullscreen, window, _| window.toggle_fullscreen()))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && this.dismiss(window, cx) {
                    cx.stop_propagation();
                }
            }))
    }

    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let nav = !MOBILE && window.viewport_size().width >= px(WIDE);
        if window.has_active_dialog(cx) || super::searching(window, cx) {
            return;
        }

        match self.page {
            Page::Chat(_) | Page::Channel(_) if !self.focus.is_focused(window) => cx.propagate(),
            Page::Settings(Section::Agents) if let Some(config) = &self.agent_config => {
                let search = config.read(cx).search().clone();
                search.update(cx, |input, cx| input.focus(window, cx));
            }
            Page::Settings(_) if nav => {
                self.settings_filter
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            _ => self.open_finder(window, cx),
        }
    }

    pub(super) fn open_settings(&mut self, cx: &mut Context<Self>) {
        if matches!(self.page, Page::Settings(_)) || self.remote.is_none() {
            return;
        }

        self.section_open = false;
        self.show(Page::Settings(Section::General), cx);
    }

    pub(super) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar = !self.sidebar;
        self.peek = false;
        self.peek_inside = false;
        self.peek_grace = None;
        cx.notify();
    }

    fn zoom(&mut self, step: Option<f32>, window: &mut Window, cx: &mut Context<Self>) {
        let current = Settings::get(cx).ui_scale();
        let scale = match step {
            Some(step) => ((current + step) * 20.).round() / 20.,
            None => Settings::default().ui_scale,
        }
        .clamp(MIN_SCALE, MAX_SCALE);
        if scale == current {
            return;
        }

        self.ui_scale
            .update(cx, |slider, cx| slider.set_value(scale * 100., window, cx));
        self.change(window, cx, |settings| settings.ui_scale = scale);
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.remote.is_none() {
            return false;
        }
        if self.renaming.take().is_some() {
            cx.notify();
            return true;
        }
        let filtering = self.settings_filter.focus_handle(cx).is_focused(window);
        if window.has_focused_input(cx) && !filtering {
            if MOBILE {
                self.focus.focus(window, cx);
            }
            return MOBILE;
        }
        if self.agent_config.take().is_some() {
            cx.notify();
            return true;
        }

        let filtered = !self.settings_filter.read(cx).value().is_empty();
        match self.page {
            Page::Settings(_) if filtered => {
                self.settings_filter
                    .update(cx, |input, cx| input.set_value("", window, cx));
                true
            }
            Page::Settings(_) if MOBILE && self.section_open => {
                self.section_open = false;
                cx.notify();
                true
            }
            Page::Home => false,
            Page::Knowledge(ref knowledge)
                if knowledge.update(cx, |knowledge, cx| knowledge.step_back(cx)) =>
            {
                true
            }
            Page::Chat(_) | Page::Channel(_) if !MOBILE => false,
            _ => {
                self.show(Page::Home, cx);
                true
            }
        }
    }
}
