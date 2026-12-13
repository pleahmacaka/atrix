use gpui_kit::component::{StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Focusable, KeystrokeEvent, ScrollHandle, SharedString, Window, div,
    px, rems,
};

use super::Chat;
use crate::style::Palette;
use crate::transcript::SlashCommand;
use crate::{motion, smooth};

#[derive(Default)]
pub struct Slash {
    pub pick: usize,
    dismissed: Option<String>,
    scroll: ScrollHandle,
}

pub fn hits(text: &str, commands: &[SlashCommand]) -> Vec<SlashCommand> {
    let Some(typed) = text.strip_prefix('/') else {
        return Vec::new();
    };
    if typed.contains(char::is_whitespace) {
        return Vec::new();
    }

    let typed = typed.to_lowercase();
    let mut hits = commands
        .iter()
        .filter(|command| command.name.to_lowercase().contains(&typed))
        .cloned()
        .collect::<Vec<_>>();
    hits.sort_by_key(|command| !command.name.to_lowercase().starts_with(&typed));

    hits
}

impl Chat {
    fn suggestions(&self, cx: &App) -> Vec<SlashCommand> {
        let text = self.input.read(cx).value();
        if self.slash.dismissed.as_deref() == Some(text.as_ref()) {
            return Vec::new();
        }

        hits(&text, &self.transcript.commands)
    }

    pub(super) fn intercept(
        &mut self,
        event: &KeystrokeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.input.focus_handle(cx).is_focused(window) || event.keystroke.modifiers.modified() {
            return;
        }
        let hits = self.suggestions(cx);
        if hits.is_empty() {
            return;
        }

        let pick = self.slash.pick.min(hits.len() - 1);
        match event.keystroke.key.as_str() {
            "up" => self.slash.pick = (pick + hits.len() - 1) % hits.len(),
            "down" => self.slash.pick = (pick + 1) % hits.len(),
            "tab" => self.complete(&hits[pick].name, window, cx),
            "enter" => {
                let typed = self
                    .input
                    .read(cx)
                    .value()
                    .trim_start_matches('/')
                    .to_owned();
                if typed == hits[pick].name {
                    return;
                }
                self.complete(&hits[pick].name, window, cx);
            }
            "escape" => self.slash.dismissed = Some(self.input.read(cx).value().to_string()),
            _ => return,
        }
        self.slash.scroll.scroll_to_item(self.slash.pick);
        cx.stop_propagation();
        cx.notify();
    }

    fn complete(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.slash.pick = 0;
        self.input.update(cx, |input, cx| {
            input.set_value(format!("/{name} "), window, cx);
            input.focus(window, cx);
        });
    }

    pub(super) fn render_commands(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let hits = self.suggestions(cx);
        let pick = self.slash.pick.min(hits.len().saturating_sub(1));
        let phases = motion::presence_by(
            "slash-commands",
            (!hits.is_empty()).then_some(((), (hits, pick))),
            window,
            cx,
        );

        phases
            .into_iter()
            .map(|phase| self.render_hits(phase, palette, window, cx))
            .collect()
    }

    fn render_hits(
        &self,
        phase: motion::Phase<(Vec<SlashCommand>, usize)>,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (hits, pick) = phase.value;
        let hover = palette.hover;

        let body = v_flex()
            .id(("slash-commands", usize::from(phase.leaving)))
            .opacity(phase.level)
            .mb(px(4. * (1. - phase.level)))
            .absolute()
            .bottom_full()
            .left_0()
            .right_0()
            .mx(if self.back { rems(0.75) } else { rems(1.5) })
            .max_h(rems(18.))
            .overflow_y_scroll()
            .track_scroll(&self.slash.scroll)
            .occlude()
            .p_1()
            .rounded_xl()
            .border_1()
            .border_color(palette.border)
            .bg(palette.raised)
            .shadow_lg()
            .children(hits.into_iter().enumerate().map(|(n, command)| {
                let name = command.name.clone();
                let (hot, track) = motion::hovering(("slash", n), window, cx);
                let row = h_flex()
                    .id(("slash", n))
                    .relative()
                    .gap_3()
                    .px_2p5()
                    .py_1p5()
                    .rounded_lg()
                    .text_sm()
                    .on_hover(track)
                    .child(motion::highlight(
                        ("slash-pick", n),
                        n == pick || hot,
                        hover,
                    ))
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
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.complete(&name, window, cx);
                    }));

                motion::edge(div().child(row))
            }));

        smooth::scroll("slash-scroll", self.slash.scroll.clone(), body, window, cx)
            .into_any_element()
    }
}
