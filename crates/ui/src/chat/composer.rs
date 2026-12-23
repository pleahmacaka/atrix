use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Textarea;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnimationExt, AnyElement, App, Context, Focusable, SharedString, Window, div, point, px,
};

use super::Chat;
use crate::menu::Dropdown;
use crate::options::Offered;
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
        let multiline = compose::grown("composer", &self.input, window, cx);
        let attachments = self.render_chips(palette, window, cx);
        let attached = attachments.is_some();
        let expanded = multiline || dictating || attached || MOBILE;
        let lower = motion::presence("composer-lower", expanded.then_some(dictating), window, cx);
        let running = self.transcript.running;
        let typed = !self.input.read(cx).value().trim().is_empty() || !self.attachments.is_empty();
        let voice = !typed && Call::shown(cx) && !self.call.read(cx).active();
        let kind = if running {
            Action::Stop
        } else if voice {
            Action::Voice
        } else {
            Action::Send
        };
        let enabled = typed && (self.room.is_some() || self.failed.is_none());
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
        let mut controls = Some(self.render_controls(palette, window, cx));
        let inline = controls.take_if(|_| !expanded);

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
        let row =
            h_flex()
                .w_full()
                .items_center()
                .gap_1()
                .child(self.render_attach(cx))
                .child(input)
                .children(inline.map(|controls| {
                    motion::fade(div().min_w_0().child(controls), "composer-inline")
                }))
                .child(action);
        let lower = motion::band(lower, |dictating| {
            let lower = div().w_full().pt_1p5();
            let lower = if *dictating {
                lower.child(Bar::new(&self.mic))
            } else {
                lower.child(
                    h_flex()
                        .w_full()
                        .min_h_6()
                        .items_center()
                        .pl_1()
                        .when(!MOBILE, |row| row.justify_end().pr_9())
                        .children(controls.take()),
                )
            };

            lower.into_any_element()
        });

        compose::pill("composer-focus", focused, expanded, palette)
            .children(attachments)
            .child(v_flex().w_full().child(row).child(lower))
            .into_any_element()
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
        } else if !ready && !self.transcript.waiting() {
            Some((false, SharedString::from("Opening session")))
        } else {
            None
        };
        let status = motion::inline(
            motion::presence("status", status, window, cx),
            |(failed, text)| {
                if *failed {
                    div()
                        .text_color(palette.danger)
                        .child(text.clone())
                        .into_any_element()
                } else {
                    let text = div().text_color(palette.muted).child(text.clone());
                    motion::pulse("status-pulse", text, window)
                }
            },
        );

        let offered = self.offered(cx);
        let defaults = Settings::defaults(&self.entry.harness, cx);
        let pick = compose::pick(cx.entity().downgrade(), Self::configure);
        let pickers = options::render("option", &offered, &defaults, &pick, palette, window, cx);
        let pickers = div()
            .relative()
            .child(pickers)
            .when(!ready, |cell| {
                cell.child(div().absolute().inset_0().occlude())
            })
            .with_spring("pickers", motion::spring(ready), |cell, phase| {
                cell.opacity(0.5 + 0.5 * phase.0.clamp(0., 1.))
            });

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
            Action::Stop => compose::round_button("cancel", true, palette, cx)
                .icon(Icon::new(IconName::Square))
                .on_click(cx.listener(|this, _, window, cx| this.stop(window, cx)))
                .into_any_element(),
            Action::Voice => compose::round_button("call", true, palette, cx)
                .icon(Icon::new(IconName::AudioLines))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.call.update(cx, |call, cx| call.start(cx));
                }))
                .into_any_element(),
            Action::Send => compose::round_button("send", enabled, palette, cx)
                .icon(Icon::new(IconName::ArrowUp))
                .on_click(cx.listener(|this, _, window, cx| this.send(false, window, cx)))
                .into_any_element(),
        }
    }
}

impl Chat {
    pub(super) fn offered(&self, cx: &App) -> Offered {
        // an old session may run on another model than the one used last
        if !self.transcript.options.is_empty() || self.entry.updated_at.is_some() {
            return self.transcript.options.clone();
        }

        let known = Settings::get(cx).options.get(&self.entry.harness);
        known.cloned().map(Offered::new).unwrap_or_default()
    }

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

                menu.item(menu::item("Files").icon(IconName::File).on_click(
                    move |_, window, cx| {
                        let _ = files.update(cx, |this, cx| this.browse(window, cx));
                    },
                ))
                .item(
                    menu::item("Paste").icon(IconName::ClipboardPaste).on_click(
                        move |_, window, cx| {
                            let Some(clipboard) = cx.read_from_clipboard() else {
                                return;
                            };
                            let _ =
                                pasted.update(cx, |this, cx| this.paste(&clipboard, window, cx));
                        },
                    ),
                )
            })
    }
}
