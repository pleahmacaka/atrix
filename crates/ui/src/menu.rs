use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{self, Input, InputState, TextareaState};
use gpui_kit::component::menu::{ContextMenu, ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::{Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, Animation, AnimationExt, AnyView, App, Bounds, ClipboardItem, Context, DismissEvent,
    Div, ElementId, Entity, EventEmitter, Focusable, Pixels, Rems, Render, SharedString,
    SpringAnimationElement, Stateful, Window, anchored, canvas, deferred, div, ease_out_quint, px,
    rems,
};

use crate::motion;
use crate::style::Palette;
use crate::touch::MOBILE;

pub const ROW: f32 = 40.;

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

pub fn item(label: impl Into<SharedString>) -> PopupMenuItem {
    let label = label.into();
    if !MOBILE {
        return PopupMenuItem::new(label);
    }

    PopupMenuItem::element(move |_, _| h_flex().h(px(ROW)).child(label.clone()))
}

pub fn search(state: &Entity<InputState>, window: &Window, cx: &App) -> impl IntoElement + use<> {
    let muted = Palette::of(cx).muted;

    editable(state).child(input(state, window, cx, |input| {
        input
            .rounded_lg()
            .px_2()
            .when(MOBILE, |input| input.large().rounded_xl().px_3())
            .prefix(Icon::new(IconName::Search).size_4().text_color(muted))
            .cleanable(true)
    }))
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

pub fn prompt(
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<TextareaState>,
) -> TextareaState {
    TextareaState::new(window, cx)
        .auto_grow(1, 8)
        .submit_on_enter(true)
        .placeholder(placeholder)
        .context_menu(false)
}

pub fn rename_field(
    placeholder: &'static str,
    value: String,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    let state = cx.new(|cx| field(placeholder, window, cx));
    state.update(cx, |state, cx| {
        state.set_value(value, window, cx);
        state.focus(window, cx);
        state.select_all(window, cx);
    });

    state
}

pub fn inline_name(
    id: impl Into<ElementId>,
    label: SharedString,
    editing: Option<&Entity<InputState>>,
    size: Rems,
    cancel: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let id = id.into();
    let line = Palette::of(cx).text.opacity(0.45);
    let shown = editing.map_or(label, |state| state.read(cx).value());
    let underline = ElementId::NamedChild(Arc::new(id.clone()), "underline".into());

    div()
        .id(id)
        .relative()
        .min_w_0()
        .text_size(size)
        .line_height(rems(1.25))
        .child(
            div()
                .truncate()
                .when(editing.is_some(), |text| {
                    text.invisible().min_w(rems(2.)).pr(px(2.))
                })
                .child(shown),
        )
        .children(editing.map(|state| {
            div()
                .absolute()
                .inset_0()
                .capture_action(move |_: &input::Escape, window, cx| cancel(window, cx))
                .child(
                    editable(state).size_full().child(
                        Input::new(state)
                            .appearance(false)
                            .xsmall()
                            .px_0()
                            .py_0()
                            .h_full()
                            .text_size(size),
                    ),
                )
        }))
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(-1.))
                .h(px(1.))
                .rounded_full()
                .bg(line)
                .with_spring(
                    underline,
                    motion::spring(editing.is_some()),
                    |line, phase| line.opacity(phase.0.clamp(0., 1.)),
                ),
        )
}

pub trait Editable: Focusable + 'static {
    fn copyable(&self) -> bool;
}

impl Editable for InputState {
    fn copyable(&self) -> bool {
        self.is_copyable()
    }
}

impl Editable for TextareaState {
    fn copyable(&self) -> bool {
        self.is_copyable()
    }
}

pub fn editable<T: Editable>(state: &Entity<T>) -> ContextMenu<Div> {
    let state = state.clone();

    div().cursor_text().context_menu(move |menu, _, cx| {
        let empty = !state.read(cx).copyable();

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

pub fn copy(label: &'static str, icon: IconName, text: impl Into<SharedString>) -> PopupMenuItem {
    let text = text.into();
    PopupMenuItem::new(label)
        .icon(icon)
        .on_click(move |_, _, cx: &mut App| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()))
        })
}

pub fn copy_message(
    text: impl Into<SharedString>,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu {
    let text = text.into();
    move |popup, _, _| popup.item(copy("Copy message", IconName::Copy, text.clone()))
}

pub fn danger(label: &'static str, icon: IconName) -> PopupMenuItem {
    let danger = Palette::new(None).danger;

    PopupMenuItem::element(move |_, _| div().text_color(danger).child(label))
        .icon(Icon::new(icon).text_color(danger))
}

type Open = Rc<dyn Fn(&mut Window, &mut Context<PopoverState>) -> AnyView>;

pub trait Dropdown: Selectable + InteractiveElement + IntoElement + 'static {
    fn dropdown(
        self,
        anchor: Anchor,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Menu<Self> {
        let build = Rc::new(build);

        self.panel(anchor, move |window, cx| {
            let build = build.clone();
            PopupMenu::build(window, cx, move |menu, window, cx| build(menu, window, cx))
        })
    }

    fn panel<V: Render + Focusable + EventEmitter<DismissEvent>>(
        mut self,
        anchor: Anchor,
        open: impl Fn(&mut Window, &mut App) -> Entity<V> + 'static,
    ) -> Menu<Self> {
        let id = self
            .interactivity()
            .element_id
            .clone()
            .unwrap_or_else(|| 0.into());
        let open: Open = Rc::new(move |window, cx| {
            let view = open(window, cx);
            view.focus_handle(cx).focus(window, cx);
            let popover = cx.entity().downgrade();
            window
                .subscribe(&view, cx, move |_, _: &DismissEvent, window, cx| {
                    let _ = popover.update(cx, |state, cx| state.dismiss(window, cx));
                })
                .detach();
            view.into()
        });

        Menu {
            id,
            anchor,
            trigger: self,
            open,
        }
    }
}

impl Dropdown for Button {}

#[derive(IntoElement)]
pub struct Menu<T: Selectable + IntoElement + 'static> {
    id: ElementId,
    anchor: Anchor,
    trigger: T,
    open: Open,
}

type Ghost = (AnyView, Bounds<Pixels>, Instant);

#[derive(Default)]
struct Opened {
    menu: Option<AnyView>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    ghost: Option<Ghost>,
}

impl<T: Selectable + IntoElement + 'static> RenderOnce for Menu<T> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = SharedString::from(format!("dropdown:{:?}", self.id));
        let opened = window.use_keyed_state(key.clone(), cx, |_, _| Opened::default());
        let reduce = cx.reduce_motion();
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
        let open = self.open.clone();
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
                        let menu = open(window, cx);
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
                        |surface, delta| surface.opacity(delta),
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
                        .child(menu)
                        .child(div().absolute().inset_0().occlude()),
                ),
            )
            .with_priority(1)
        });

        div().child(popover).children(ghost)
    }
}
