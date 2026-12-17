use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnimationExt, AnyElement, App, ClipboardItem, Context, Div, ElementId, Hsla,
    InteractiveElement, Interactivity, RenderOnce, SharedString, Stateful, Window, div,
};

use super::super::Chat;
use super::prose;
use crate::menu::{self, Dropdown};
use crate::motion;
use crate::style::Palette;

const COPIED: Duration = Duration::from_millis(1400);

type Tracker = Box<dyn Fn(&bool, &mut Window, &mut App)>;

#[derive(Default)]
struct CopyFeedback {
    at: Option<Instant>,
    serial: u64,
}

impl Chat {
    pub(super) fn render_agent(
        &self,
        index: usize,
        text: &str,
        live: bool,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let finished = !live;
        let last = self.last_agent == Some(index);
        let source = super::super::memo::prose(&ElementId::from(("agent", index)), text)
            .source
            .clone();
        let (hot, track) = motion::hovering(("agent-hover", index), window, cx);
        let shown = last || hot;

        let reply = div()
            .id(("agent-reply", index))
            .on_hover(track)
            .w_full()
            .min_w_0()
            .child(
                div()
                    .id(("agent-menu", index))
                    .context_menu(menu::copy_message(source.clone()))
                    .w_full()
                    .min_w_0()
                    .child(prose(("agent", index), text, cx)),
            );

        if finished {
            let actions = self
                .render_reply_actions(index, source, palette, window, cx)
                .with_spring(
                    ("agent-actions", index),
                    motion::spring(shown).from(false),
                    move |row, phase| row.opacity(phase.0.clamp(0., 1.)),
                );

            reply.child(actions).into_any_element()
        } else {
            reply.into_any_element()
        }
    }

    fn render_reply_actions(
        &self,
        index: usize,
        text: SharedString,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (muted, ink, hover) = (palette.muted, palette.text, palette.hover);

        let feedback = window.use_keyed_state(("reply-copy-state", index), cx, |_, _| {
            CopyFeedback::default()
        });
        let copied = feedback.read(cx).at.is_some_and(|at| at.elapsed() < COPIED);
        let glyph = if copied {
            IconName::Check
        } else {
            IconName::Copy
        };
        let phases = motion::presence_by(
            ("reply-copy-glyph", index),
            Some((copied, glyph)),
            window,
            cx,
        );
        let copy_glyph = motion::blend(phases, |icon| {
            h_flex()
                .w_full()
                .justify_center()
                .items_center()
                .child(Icon::new(*icon).size_3p5())
                .into_any_element()
        });

        let clipboard = text.clone();
        let state = feedback.clone();
        let copy = motion::hovered(
            ("reply-copy-hover", index),
            div()
                .id(("reply-copy", index))
                .flex()
                .items_center()
                .justify_center()
                .size_6()
                .rounded_full()
                .cursor_pointer()
                .child(copy_glyph)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(clipboard.to_string()));
                    let serial = state.update(cx, |state, cx| {
                        state.serial = state.serial.wrapping_add(1);
                        state.at = Some(Instant::now());
                        cx.notify();
                        state.serial
                    });
                    let feedback = state.clone();
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(COPIED).await;
                        feedback.update(cx, |state, cx| {
                            if state.serial == serial {
                                state.at = None;
                                cx.notify();
                            }
                        });
                        let _ = this.update(cx, |_, cx| cx.notify());
                    })
                    .detach();
                    cx.notify();
                })),
            window,
            cx,
            move |button, level| {
                button
                    .text_color(motion::mix(muted, ink, level))
                    .bg(hover.opacity(level))
            },
        );

        let shared = text.clone();
        let share = motion::hovered(
            ("reply-share-hover", index),
            div()
                .id(("reply-share", index))
                .flex()
                .items_center()
                .justify_center()
                .size_6()
                .rounded_full()
                .cursor_pointer()
                .child(Icon::new(IconName::Share).size_3p5())
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(shared.to_string()));
                })),
            window,
            cx,
            move |button, level| {
                button
                    .text_color(motion::mix(muted, ink, level))
                    .bg(hover.opacity(level))
            },
        );

        let (hot, track) = motion::hovering(("reply-more-hover", index), window, cx);
        let trigger = MenuTrigger {
            base: div().id(("reply-more", index)),
            selected: false,
            open: false,
            hot,
            track: Box::new(track),
            muted,
            ink,
            hover,
            index,
        };
        let quoted = text;
        let more = trigger.dropdown(Anchor::TopRight, move |menu, _, _| {
            menu.item(menu::copy("Copy", IconName::Copy, quoted.clone()))
        });

        h_flex()
            .items_center()
            .gap_0p5()
            .pt_1()
            .child(copy)
            .child(share)
            .child(more)
    }
}

#[derive(IntoElement)]
struct MenuTrigger {
    base: Stateful<Div>,
    selected: bool,
    open: bool,
    hot: bool,
    track: Tracker,
    muted: Hsla,
    ink: Hsla,
    hover: Hsla,
    index: usize,
}

impl Selectable for MenuTrigger {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.selected
    }

    fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    fn is_open(&self) -> bool {
        self.open
    }
}

impl InteractiveElement for MenuTrigger {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl Dropdown for MenuTrigger {}

impl RenderOnce for MenuTrigger {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let Self {
            base,
            selected: _,
            open,
            hot,
            track,
            muted,
            ink,
            hover,
            index,
        } = self;
        let active = hot || open;
        let icon = Icon::new(IconName::Ellipsis).size_3p5().with_spring(
            ("reply-more-icon", index),
            motion::spring(active),
            move |icon, phase| icon.text_color(motion::mix(muted, ink, phase.0.clamp(0., 1.))),
        );

        base.flex()
            .items_center()
            .justify_center()
            .size_6()
            .rounded_full()
            .cursor_pointer()
            .on_hover(move |hovered, window, cx| track(hovered, window, cx))
            .child(icon)
            .with_spring(
                ("reply-more-bg", index),
                motion::spring(active),
                move |button, phase| button.bg(hover.opacity(phase.0.clamp(0., 1.))),
            )
    }
}
