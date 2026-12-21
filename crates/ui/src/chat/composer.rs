use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Textarea;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::shimmer::ShimmerText;
use gpui_kit::component::{Disableable, Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, AnyElement, Context, Focusable, SharedString, Window, div, point, px};

use super::Chat;
use crate::menu::Dropdown;
use crate::settings::Settings;
use crate::style::Palette;
use crate::voice::call::Call;
use crate::voice::mic::Bar;
use crate::workspace::MOBILE;
use crate::{compose, menu, motion, options};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Stop,
    Voice,
    Send,
}

impl Chat {
    pub(super) fn render_composer(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.snap_lines(cx);
        let focused = self.input.focus_handle(cx).is_focused(window);
        let dictating = self.mic.read(cx).active();
        let bar = motion::presence("composer-bar", dictating.then_some(()), window, cx);
        let bar_shown = !bar.is_empty();
        let multiline = compose::grown("composer", &self.input, window, cx);
        let attachments = self.render_chips(palette, window, cx);
        let attached = attachments.is_some();
        let expanded = multiline || bar_shown || attached || MOBILE;
        let running = self.transcript.running;
        let ready = self.room.is_some();
        let typed = !self.input.read(cx).value().trim().is_empty() || !self.attachments.is_empty();
        let voice = !typed && Call::shown(cx) && !self.call.read(cx).active();
        let kind = if running {
            Action::Stop
        } else if voice {
            Action::Voice
        } else {
            Action::Send
        };
        let enabled = ready && typed;
        let action = motion::presence_by(
            "composer-action",
            (!dictating).then_some((kind, (kind, enabled))),
            window,
            cx,
        );
        let action = motion::slot(action, |(kind, enabled)| {
            self.render_action(*kind, *enabled, palette, cx)
        })
        .into_any_element();
        let chips = self.render_controls(palette, window, cx);

        let chat = cx.entity().downgrade();
        let textarea = Textarea::new(&self.input)
            .appearance(false)
            .px_0()
            .w_full()
            .on_paste(move |clipboard, window, cx| {
                chat.update(cx, |this, cx| this.paste(clipboard, window, cx))
                    .unwrap_or(false)
            });
        let input = menu::editable(&self.input)
            .flex_1()
            .min_w_0()
            .child(compose::grow("composer", &self.input, textarea, window, cx));
        let row = h_flex()
            .w_full()
            .items_center()
            .gap_1()
            .child(self.render_attach(cx))
            .child(input);
        let inline = !dictating && !expanded;
        let mut pill = compose::pill("composer-focus", focused, expanded, palette);
        pill = pill.children(attachments);
        pill = if inline {
            pill.child(row.child(chips).child(action))
        } else {
            let mut pill = pill.child(row.child(action));
            if bar_shown {
                pill = pill.child(motion::band(bar, |_| {
                    Bar::new(&self.mic).into_any_element()
                }));
            } else {
                pill = pill.child(h_flex().w_full().items_center().gap_1().pl_1().child(chips));
            }
            pill
        };

        pill.into_any_element()
    }

    fn render_controls(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ready = self.room.is_some();

        let status = if let Some(failed) = &self.failed {
            Some((true, failed.clone()))
        } else if let Some(error) = self.mic.read(cx).error() {
            Some((true, error))
        } else if !ready {
            Some((false, SharedString::from("Opening session")))
        } else {
            None
        };
        let active = window.is_window_active();
        let status = motion::slot(
            motion::presence("status", status, window, cx),
            |(failed, text)| {
                if *failed {
                    div()
                        .text_color(palette.danger)
                        .child(text.clone())
                        .into_any_element()
                } else if active {
                    ShimmerText::new(text.clone()).into_any_element()
                } else {
                    div()
                        .text_color(palette.muted)
                        .child(text.clone())
                        .into_any_element()
                }
            },
        );

        let pickers = options::render(
            "option",
            &self.transcript.options,
            &Settings::defaults(&self.entry.harness, cx),
            &compose::pick(cx.entity().downgrade(), Self::configure),
            palette,
            window,
            cx,
        )
        .into_any_element();

        h_flex()
            .items_center()
            .gap_1()
            .min_w_0()
            .text_sm()
            .text_color(palette.muted)
            .child(pickers)
            .child(status)
            .child(self.mic.clone())
            .child(self.call.clone())
            .into_any_element()
    }

    fn render_action(
        &self,
        kind: Action,
        enabled: bool,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match kind {
            Action::Stop => compose::round_button("cancel", palette, cx)
                .icon(Icon::new(IconName::Square))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
                .into_any_element(),
            Action::Voice => compose::round_button("call", palette, cx)
                .icon(Icon::new(IconName::AudioLines))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.call.update(cx, |call, cx| call.start(cx));
                }))
                .into_any_element(),
            Action::Send => compose::round_button("send", palette, cx)
                .icon(Icon::new(IconName::ArrowUp))
                .disabled(!enabled)
                .when(enabled, |button| button.cursor_pointer())
                .on_click(cx.listener(|this, _, window, cx| this.send(false, window, cx)))
                .into_any_element(),
        }
    }
}

impl Chat {
    fn snap_lines(&self, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let Some(line) = input.line_height().filter(|line| *line > px(0.)) else {
            return;
        };
        let offset = input.scroll_offset();
        let snapped = line * (offset.y / line).round();
        if (snapped - offset.y).abs() < px(0.5) {
            return;
        }

        self.input.update(cx, |input, cx| {
            input.set_scroll_offset(point(offset.x, snapped), cx);
        });
    }

    fn render_attach(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();

        Button::new("attach")
            .ghost()
            .icon(Icon::new(IconName::Plus))
            .rounded_full()
            .cursor_pointer()
            .dropdown(Anchor::BottomLeft, move |menu, _, _| {
                let files = view.clone();
                let pasted = view.clone();

                menu.item(PopupMenuItem::new("Files").icon(IconName::File).on_click(
                    move |_, window, cx| {
                        let _ = files.update(cx, |this, cx| this.browse(window, cx));
                    },
                ))
                .item(
                    PopupMenuItem::new("Paste")
                        .icon(IconName::ClipboardPaste)
                        .on_click(move |_, window, cx| {
                            let Some(clipboard) = cx.read_from_clipboard() else {
                                return;
                            };
                            let _ =
                                pasted.update(cx, |this, cx| this.paste(&clipboard, window, cx));
                        }),
                )
            })
    }
}
