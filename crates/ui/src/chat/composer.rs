use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Textarea;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::shimmer::ShimmerText;
use gpui_kit::component::{Disableable, Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, AnyElement, Context, Focusable, SharedString, Window, div, point, px};

use super::Chat;
use crate::menu::Dropdown;
use crate::settings::Settings;
use crate::style::Palette;
use crate::voice::mic::Bar;
use crate::{compose, menu, motion, options};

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
        let controls = motion::presence("controls", Some(dictating), window, cx);

        let chat = cx.entity().downgrade();
        let input = menu::editable(&self.input).child(
            Textarea::new(&self.input)
                .appearance(false)
                .px_0()
                .on_paste(move |clipboard, window, cx| {
                    chat.update(cx, |this, cx| this.paste(clipboard, window, cx))
                        .unwrap_or(false)
                }),
        );

        compose::card("composer-focus", focused, palette)
            .child(
                div()
                    .children(self.render_chips(palette, window, cx))
                    .child(input),
            )
            .child(motion::blend(controls, |dictating| {
                if *dictating {
                    Bar::new(&self.mic).into_any_element()
                } else {
                    self.render_controls(palette, window, cx)
                }
            }))
            .into_any_element()
    }

    fn render_controls(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let running = self.transcript.running;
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
        let status = motion::slot(
            motion::presence("status", status, window, cx),
            |(failed, text)| {
                if *failed {
                    div()
                        .text_color(palette.danger)
                        .child(text.clone())
                        .into_any_element()
                } else {
                    ShimmerText::new(text.clone()).into_any_element()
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

        let action = motion::slot(
            motion::presence("action", Some(running), window, cx),
            |running| {
                if *running {
                    Button::new("cancel")
                        .primary()
                        .small()
                        .icon(Icon::new(IconName::Square))
                        .rounded_full()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
                        .into_any_element()
                } else {
                    Button::new("send")
                        .primary()
                        .small()
                        .icon(Icon::new(IconName::ArrowRight))
                        .rounded_full()
                        .disabled(!ready)
                        .when(ready, |button| button.cursor_pointer())
                        .on_click(cx.listener(|this, _, window, cx| this.send(false, window, cx)))
                        .into_any_element()
                }
            },
        );

        h_flex()
            .justify_between()
            .items_center()
            .child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .text_color(palette.muted)
                    .child(self.render_attach(cx))
                    .child(pickers)
                    .child(status),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(self.mic.clone())
                    .child(self.call.clone())
                    .child(action),
            )
            .into_any_element()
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
            .small()
            .icon(Icon::new(IconName::Plus))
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
