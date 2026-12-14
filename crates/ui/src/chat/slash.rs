use gpui_kit::component::input::SelectAll;
use gpui_kit::component::{StyledExt, WindowExt};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Focusable, Global, KeystrokeEvent, SharedString, WeakEntity, Window,
    div,
};

use super::Chat;
use crate::compose::suggest::Key;
use crate::transcript::SlashCommand;

struct Recent(WeakEntity<Chat>);

impl Global for Recent {}

impl Chat {
    fn suggestions(&self, cx: &App) -> Vec<SlashCommand> {
        let text = self.input.read(cx).value();
        let Some(typed) = text.strip_prefix('/') else {
            return Vec::new();
        };
        if !self.slash.open(&text) || typed.contains(char::is_whitespace) {
            return Vec::new();
        }

        let typed = typed.to_lowercase();
        let mut hits = self
            .transcript
            .commands
            .iter()
            .filter(|command| command.name.to_lowercase().contains(&typed))
            .cloned()
            .collect::<Vec<_>>();
        hits.sort_by_key(|command| !command.name.to_lowercase().starts_with(&typed));

        hits
    }

    pub(super) fn recent(&self, cx: &mut Context<Self>) {
        cx.set_global(Recent(cx.entity().downgrade()));
    }

    fn shown(&self, input: bool, window: &Window, cx: &App) -> bool {
        if input {
            window.is_action_available_in(&SelectAll, &self.input.focus_handle(cx))
        } else {
            window.is_action_available_in(&crate::Find, &self.anchor)
        }
    }

    fn claim(&self, input: bool, window: &Window, cx: &mut Context<Self>) -> bool {
        if !self.shown(input, window, cx) {
            return false;
        }

        let me = cx.entity_id();
        let taken = cx
            .try_global::<Recent>()
            .and_then(|recent| recent.0.upgrade())
            .is_some_and(|chat| chat.entity_id() != me && chat.read(cx).shown(input, window, cx));
        if taken {
            return false;
        }
        self.recent(cx);

        true
    }

    fn shortcut(
        &mut self,
        event: &KeystrokeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;

        if keystroke.key == "escape" {
            if self
                .naming
                .as_ref()
                .is_some_and(|naming| naming.focused(window, cx))
            {
                self.cancel_title(cx);
                return true;
            }
            if self
                .find
                .as_ref()
                .is_some_and(|find| find.focused(window, cx))
            {
                self.close_find(window, cx);
                return true;
            }
            return false;
        }

        if keystroke.key == "f" && modifiers.secondary(cx) && !modifiers.alt && !modifiers.shift {
            if window.has_active_dialog(cx)
                || crate::workspace::searching(window, cx)
                || !self.claim(false, window, cx)
            {
                return false;
            }
            self.open_find(window, cx);
            return true;
        }

        let slash = keystroke.key_char.as_deref() == Some("/")
            && !modifiers.control
            && !modifiers.alt
            && !modifiers.platform;
        if !slash || window.has_focused_input(cx) || !self.claim(true, window, cx) {
            return false;
        }
        self.input.update(cx, |input, cx| {
            if input.value().is_empty() {
                input.set_value("/", window, cx);
            }
            input.focus(window, cx);
        });

        true
    }

    pub(super) fn intercept(
        &mut self,
        event: &KeystrokeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.shortcut(event, window, cx) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if !self.input.focus_handle(cx).is_focused(window) || event.keystroke.modifiers.modified() {
            return;
        }

        let key = event.keystroke.key.as_str();
        let text = self.input.read(cx).value().to_string();
        let mut hits = self.suggestions(cx);
        let handled = if hits.is_empty() {
            self.mention_key(key, &text, window, cx)
        } else {
            match self.slash.key(key, &text, hits.len()) {
                Key::Pass => false,
                Key::Moved => true,
                Key::Pick(ix) => {
                    let name = hits.swap_remove(ix).name;
                    let sent = key == "enter" && text.trim_start_matches('/') == name;
                    if !sent {
                        self.complete(&name, window, cx);
                    }
                    !sent
                }
            }
        };
        if handled {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn complete(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.slash.reset();
        self.input.update(cx, |input, cx| {
            input.set_value(format!("/{name} "), window, cx);
            input.focus(window, cx);
        });
    }

    pub(super) fn render_commands(
        &self,
        shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let hits = if shown {
            self.suggestions(cx)
        } else {
            Vec::new()
        };
        let mut popups = self.slash.render(
            "slash",
            hits,
            self.inset(),
            window,
            cx,
            |row, command, palette, cx| {
                let name = command.name.clone();
                row.gap_3()
                    .child(
                        div()
                            .flex_none()
                            .font_semibold()
                            .child(SharedString::from(format!("/{}", command.name))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(palette.muted)
                            .child(SharedString::from(command.description)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.complete(&name, window, cx);
                    }))
            },
        );
        popups.extend(self.render_mentions(shown, window, cx));

        popups
    }

    pub(super) fn inset(&self) -> f32 {
        if self.back { 0.75 } else { 1.5 }
    }
}
