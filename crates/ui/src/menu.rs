use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{self, Input, InputState};
use gpui_kit::component::menu::{ContextMenu, ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, Animation, AnimationExt, App, Bounds, ClipboardItem, Context, DismissEvent, Div,
    ElementId, Entity, Focusable, Pixels, SharedString, SpringAnimationElement, Window, anchored,
    canvas, deferred, div, ease_out_quint, px,
};

use crate::motion;
use crate::style::Palette;

pub fn input(
    state: &Entity<InputState>,
    window: &Window,
    cx: &App,
    build: impl FnOnce(Input) -> Input,
) -> SpringAnimationElement<Input> {
    let palette = Palette::of(cx);
    let focused = state.focus_handle(cx).is_focused(window);
    let id = ElementId::NamedInteger("input-focus".into(), state.entity_id().as_u64());

    build(Input::new(state).focus_bordered(false)).with_spring(
        id,
        motion::spring(focused),
        move |input, phase| {
            input.border_color(motion::mix(
                palette.border,
                palette.text,
                0.35 * phase.0.clamp(0., 1.),
            ))
        },
    )
}

pub fn field(
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<InputState>,
) -> InputState {
    InputState::new(window, cx)
        .placeholder(placeholder)
        .context_menu(false)
}

pub fn editable(state: &Entity<InputState>) -> ContextMenu<Div> {
    let state = state.clone();

    div().cursor_text().context_menu(move |menu, _, cx| {
        let empty = !state.read(cx).is_copyable();

        menu.action_context(state.focus_handle(cx))
            .menu_with_icon_and_disabled("Cut", IconName::Scissors, Box::new(input::Cut), empty)
            .menu_with_icon_and_disabled("Copy", IconName::Copy, Box::new(input::Copy), empty)
            .menu_with_icon("Paste", IconName::ClipboardPaste, Box::new(input::Paste))
            .separator()
            .menu_with_icon(
                "Select all",
                IconName::TextCursorInput,
                Box::new(input::SelectAll),
            )
    })
}

pub fn copy(label: &'static str, icon: IconName, text: String) -> PopupMenuItem {
    PopupMenuItem::new(label)
        .icon(icon)
        .on_click(move |_, _, cx: &mut App| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
        })
}

pub fn copy_message(
    text: String,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu {
    move |popup, _, _| popup.item(copy("Copy message", IconName::Copy, text.clone()))
}

type Build = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

pub trait Dropdown: Selectable + InteractiveElement + IntoElement + 'static {
    fn dropdown(
        mut self,
        anchor: Anchor,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Menu<Self> {
        let id = self
            .interactivity()
            .element_id
            .clone()
            .unwrap_or_else(|| 0.into());

        Menu {
            id,
            anchor,
            trigger: self,
            build: Rc::new(build),
        }
    }
}

impl Dropdown for Button {}

#[derive(IntoElement)]
pub struct Menu<T: Selectable + IntoElement + 'static> {
    id: ElementId,
    anchor: Anchor,
    trigger: T,
    build: Build,
}

type Ghost = (Entity<PopupMenu>, Bounds<Pixels>, Instant);

#[derive(Default)]
struct Opened {
    menu: Option<Entity<PopupMenu>>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    ghost: Option<Ghost>,
}

impl<T: Selectable + IntoElement + 'static> RenderOnce for Menu<T> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = SharedString::from(format!("dropdown:{:?}", self.id));
        let opened = window.use_keyed_state(key.clone(), cx, |_, _| Opened::default());
        let reduce = cx.reduce_motion();
        let below = matches!(
            self.anchor,
            Anchor::TopLeft | Anchor::TopCenter | Anchor::TopRight
        );
        let drift = if below { -motion::LIFT } else { motion::LIFT };
        let ghost = opened.update(cx, |opened, _| {
            if opened
                .ghost
                .as_ref()
                .is_some_and(|(_, _, since)| since.elapsed() >= motion::EXIT)
            {
                opened.ghost = None;
            }
            opened.ghost.clone()
        });
        let build = self.build.clone();
        let closed = opened.downgrade();

        let popover = Popover::new(key)
            .appearance(false)
            .overlay_closable(false)
            .trigger(self.trigger)
            .anchor(self.anchor)
            .on_open_change(move |open, _, cx| {
                if *open {
                    return;
                }
                let _ = closed.update(cx, |opened, cx| {
                    let menu = opened.menu.take();
                    if let (Some(menu), Some(bounds), false) = (menu, opened.bounds.get(), reduce) {
                        opened.ghost = Some((menu, bounds, Instant::now()));
                    }
                    cx.notify();
                });
            })
            .content(move |_, window, cx| {
                let menu = match opened.read(cx).menu.clone() {
                    Some(menu) => menu,
                    None => {
                        let build = build.clone();
                        let menu = PopupMenu::build(window, cx, move |menu, window, cx| {
                            build(menu, window, cx)
                        });
                        menu.focus_handle(cx).focus(window, cx);
                        let popover = cx.entity().downgrade();
                        window
                            .subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
                                let _ = popover.update(cx, |state, cx| state.dismiss(window, cx));
                            })
                            .detach();
                        opened.update(cx, |opened, _| opened.menu = Some(menu.clone()));
                        menu
                    }
                };
                let bounds = opened.read(cx).bounds.clone();

                div()
                    .relative()
                    .child(menu)
                    .child(
                        canvas(move |frame, _, _| bounds.set(Some(frame)), |_, _, _, _| {})
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                    )
                    .with_animation(
                        "menu-enter",
                        Animation::new(motion::ENTER).with_easing(ease_out_quint()),
                        move |surface, delta| surface.opacity(delta).top(px(drift * (1. - delta))),
                    )
            });

        let ghost = ghost.map(|(menu, bounds, since)| {
            window.request_animation_frame();
            let level = motion::level(since, true, Instant::now(), false);

            deferred(
                anchored().position(bounds.origin).child(
                    div()
                        .relative()
                        .w(bounds.size.width)
                        .h(bounds.size.height)
                        .opacity(level)
                        .top(px(drift * (1. - level)))
                        .child(menu)
                        .child(div().absolute().inset_0().occlude()),
                ),
            )
            .with_priority(1)
        });

        div().child(popover).children(ghost)
    }
}
