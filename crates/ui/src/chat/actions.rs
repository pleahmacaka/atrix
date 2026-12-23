use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, AnyElement, ClipboardItem, Context, Div, ElementId, SharedString, Window, div, px,
};

use super::super::Chat;
use crate::style::Palette;
use crate::touch::MOBILE;
use crate::{menu, motion};

const COPIED: Duration = Duration::from_millis(1400);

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
        let source = (self.memo)
            .prose(&ElementId::from(("agent", index)), text)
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
                    .child(self.prose(("agent", index), text, cx)),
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

        let clipboard = text;
        let state = feedback.clone();
        let copy = motion::hovered(
            ("reply-copy-hover", index),
            div()
                .id(("reply-copy", index))
                .flex()
                .items_center()
                .justify_center()
                .size_6()
                .when(MOBILE, |button| button.size_10().m(px(-8.)))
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

        h_flex().items_center().pt_1().child(copy)
    }
}
