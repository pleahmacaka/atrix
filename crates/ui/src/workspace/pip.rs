use std::collections::HashMap;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, Root, Sizable, StyledExt, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, AnyElement, AnyWindowHandle, App, Bounds, Context, Entity, FocusHandle, Global,
    Pixels, SharedString, StyleRefinement, Subscription, WeakEntity, Window, WindowBounds,
    WindowOptions, div, point, px, size,
};
use serde::{Deserialize, Serialize};

use super::Workspace;
use super::privacy::{veil, veiled};
use super::sessions::key_text;
use crate::chat::{Chat, ChatEvent, Place};
use crate::privacy::{Lock, Sharing};
use crate::settings::Settings;
use crate::style::Palette;
use crate::{ClosePane, Parked, Profile, Topmost, motion};

const SIZE: (f32, f32) = (420., 640.);

const MIN_SIZE: (f32, f32) = (320., 360.);

#[derive(Default)]
struct Pips(HashMap<String, AnyWindowHandle>);

impl Global for Pips {}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Saved {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    pinned: bool,
}

pub(super) struct Pip {
    chat: Entity<Chat>,
    key: String,
    title: String,
    pinned: bool,
    bounds: Bounds<Pixels>,
    workspace: WeakEntity<Workspace>,
    home: AnyWindowHandle,
    own: AnyWindowHandle,
    focus: FocusHandle,
    lock: Entity<Lock>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub(super) fn pop_out(
        &mut self,
        chat: Entity<Chat>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = cx.entity().downgrade();
        let focus = window.is_window_active();
        if let Err(error) = open(chat.clone(), workspace, window.window_handle(), focus, cx) {
            log::warn!("cannot open the chat window: {error:#}");
            return;
        }

        self.forget_tab(chat.entity_id());
        self.detach_pane(chat.entity_id(), window, cx);
    }

    pub(super) fn adopt(
        &mut self,
        chat: Entity<Chat>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        chat.update(cx, |chat, cx| chat.rehome(window, cx));
        let pane = self.wrap(chat, window, cx);
        self.place(pane, true, window, cx);
    }
}

pub(super) fn popped(key: &(String, String, String), cx: &App) -> bool {
    cx.try_global::<Pips>()
        .is_some_and(|pips| pips.0.contains_key(&key_text(key)))
}

pub(super) fn raise(key: &(String, String, String), activate: bool, cx: &mut App) -> bool {
    let Some(handle) = cx
        .try_global::<Pips>()
        .and_then(|pips| pips.0.get(&key_text(key)).copied())
    else {
        return false;
    };

    handle
        .update(cx, |_, window, _| {
            if activate {
                window.activate_window();
            }
        })
        .is_ok()
}

fn open(
    chat: Entity<Chat>,
    workspace: WeakEntity<Workspace>,
    home: AnyWindowHandle,
    focus: bool,
    cx: &mut App,
) -> anyhow::Result<()> {
    let key = key_text(&chat.read(cx).key());
    let saved = load(cx).get(&key).copied();
    let origin = saved.map(|saved| point(px(saved.x), px(saved.y)));
    let extent = saved.map_or(size(px(SIZE.0), px(SIZE.1)), |saved| {
        size(px(saved.width), px(saved.height))
    });
    let visible = origin.filter(|origin| {
        cx.displays()
            .iter()
            .any(|display| display.bounds().contains(origin))
    });
    let bounds = match visible {
        Some(origin) => Bounds::new(origin, extent),
        None => Bounds::centered(None, extent, cx),
    };
    let pinned = saved.is_some_and(|saved| saved.pinned);
    let parked = cx.has_global::<Parked>();
    let mut options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
        focus: focus && !parked,
        app_id: Some("atrix".into()),
        window_background: Settings::get(cx).background(),
        ..TitleBar::window_options()
    };
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title = Some(chat.read(cx).title().into());
    }

    let registered = key.clone();
    let handle = cx.open_window(options, move |window, cx| {
        let pip = cx.new(|cx| Pip::new(chat, key, pinned, workspace, home, window, cx));
        cx.new(|cx| Root::new(pip, window, cx))
    })?;
    if pinned {
        handle.update(cx, |_, window, cx| topmost(window, true, cx))?;
    }
    cx.default_global::<Pips>()
        .0
        .insert(registered, handle.into());

    Ok(())
}

impl Pip {
    fn new(
        chat: Entity<Chat>,
        key: String,
        pinned: bool,
        workspace: WeakEntity<Workspace>,
        home: AnyWindowHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        chat.update(cx, |chat, cx| {
            chat.rehome(window, cx);
            chat.set_place(Place::Window, cx);
            chat.focus(window, cx);
        });
        let subscriptions = vec![
            cx.subscribe_in(&chat, window, |this, chat, event, window, cx| match event {
                ChatEvent::Renamed => this.refresh(cx),
                ChatEvent::Titled => {
                    let _ = this
                        .workspace
                        .update(cx, |workspace, cx| workspace.retitle(chat, cx));
                }
                ChatEvent::Closed => {
                    this.refresh(cx);
                    window.remove_window();
                }
                ChatEvent::Failed | ChatEvent::Back | ChatEvent::PopOut | ChatEvent::Sent => {}
            }),
            cx.observe_window_bounds(window, |this, window, _| this.bounds = window.bounds()),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
            cx.observe_global::<Sharing>(|_, cx| cx.notify()),
            cx.on_app_quit(|this, cx| {
                this.remember(cx);
                async {}
            }),
        ];
        cx.on_release(|this, cx| this.forget(cx)).detach();

        Self {
            title: chat.read(cx).title(),
            chat,
            key,
            pinned,
            bounds: window.bounds(),
            workspace,
            home,
            own: window.window_handle(),
            focus: cx.focus_handle(),
            lock: cx.new(|cx| Lock::new(true, window, cx)),
            _subscriptions: subscriptions,
        }
    }

    fn refresh(&self, cx: &mut Context<Self>) {
        let _ = self
            .workspace
            .update(cx, |workspace, cx| workspace.refresh(cx));
    }

    fn forget(&self, cx: &mut App) {
        self.remember(cx);

        let pips = cx.default_global::<Pips>();
        if pips.0.get(&self.key) == Some(&self.own) {
            pips.0.remove(&self.key);
        }
    }

    fn remember(&self, cx: &App) {
        let mut all = load(cx);
        all.insert(
            self.key.clone(),
            Saved {
                x: f32::from(self.bounds.origin.x),
                y: f32::from(self.bounds.origin.y),
                width: f32::from(self.bounds.size.width),
                height: f32::from(self.bounds.size.height),
                pinned: self.pinned,
            },
        );
        save(&all, cx);
    }

    fn toggle_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pinned = !self.pinned;
        topmost(window, self.pinned, cx);
        self.remember(cx);
        cx.notify();
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (chat, workspace, home) = (self.chat.clone(), self.workspace.clone(), self.home);
        window.remove_window();
        cx.defer(move |cx| {
            let _ = home.update(cx, |_, window, cx| {
                let _ = workspace.update(cx, |workspace, cx| workspace.adopt(chat, window, cx));
            });
        });
    }

    fn render_pin(&self, palette: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let (muted, accent) = (palette.muted, cx.theme().primary);

        div()
            .id("pip-pin")
            .occlude()
            .relative()
            .size_6()
            .flex()
            .items_center()
            .justify_center()
            .rounded_lg()
            .cursor_pointer()
            .tooltip(|window, cx| Tooltip::new("Keep on top").build(window, cx))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_pin(window, cx)))
            .child(motion::highlight(
                "pip-pin-fill",
                self.pinned,
                accent.opacity(0.18),
            ))
            .child(Icon::new(IconName::Pin).size_3p5().with_spring(
                "pip-pin-icon",
                motion::spring(self.pinned),
                move |icon, phase| icon.text_color(motion::mix(muted, accent, phase.0)),
            ))
            .into_any_element()
    }
}

impl Render for Pip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let title = self.chat.read(cx).title();
        if title != self.title {
            window.set_window_title(&title);
            self.title.clone_from(&title);
        }
        let pin = cx
            .has_global::<Topmost>()
            .then(|| self.render_pin(&palette, cx));
        let chat = self
            .chat
            .clone()
            .cached(StyleRefinement::default().size_full());
        let chat = veil("veil-pip", veiled(cx).1, chat, window, cx);

        v_flex()
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &ClosePane, window, _| window.remove_window()))
            .bg(palette.window)
            .text_color(palette.text)
            .child(
                TitleBar::new().child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .pr_1()
                        .gap_1()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_medium()
                                .child(SharedString::from(title)),
                        )
                        .children(pin)
                        .child(
                            div().occlude().child(
                                Button::new("pip-back")
                                    .ghost()
                                    .small()
                                    .icon(Icon::new(IconName::SquareArrowOutUpLeft))
                                    .tooltip("Bring back")
                                    .cursor_pointer()
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.back(window, cx)),
                                    ),
                            ),
                        ),
                ),
            )
            .child(div().flex_1().min_h_0().child(chat))
            .child(self.lock.clone())
    }
}

fn topmost(window: &Window, on: bool, cx: &App) {
    if let Some(topmost) = cx.try_global::<Topmost>() {
        (topmost.0)(window, on);
    }
}

fn store(cx: &App) -> Option<PathBuf> {
    cx.global::<Profile>()
        .data_dir
        .as_ref()
        .map(|dir| dir.join("pip.json"))
}

fn load(cx: &App) -> HashMap<String, Saved> {
    store(cx)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save(all: &HashMap<String, Saved>, cx: &App) {
    let Some(path) = store(cx) else {
        return;
    };
    let written = serde_json::to_string(all)
        .map_err(std::io::Error::other)
        .and_then(|json| std::fs::write(path, json));
    if let Err(error) = written {
        log::warn!("cannot save the chat window: {error}");
    }
}
