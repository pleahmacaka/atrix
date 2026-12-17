use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Subscription, Window};

use super::Chat;
use crate::menu;
use crate::voice::mic::{Mic, MicEvent};

pub(super) const PROMPT: &str = "Ask anything";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Fixed,
    Pane,
    Window,
}

impl Chat {
    pub(super) fn listen(
        input: &Entity<TextareaState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(input, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter {
                shift: false,
                secondary,
            } => this.send(*secondary, window, cx),
            InputEvent::Focus => this.recent(cx),
            InputEvent::Change => {
                this.slash.reset();
                this.keep(cx);
                cx.notify();
            }
            _ => cx.notify(),
        })
    }

    pub(super) fn hear(
        mic: &Entity<Mic>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Subscription; 2] {
        [
            cx.observe(mic, |_, _, cx| cx.notify()),
            cx.subscribe_in(mic, window, |this, _, _: &MicEvent, window, cx| {
                this.send(false, window, cx)
            }),
        ]
    }

    pub fn set_place(&mut self, place: Place, cx: &mut Context<Self>) {
        if self.place != place {
            self.place = place;
            self.shared &= place != Place::Window;
            cx.notify();
        }
    }

    pub fn title(&self) -> String {
        self.entry.label()
    }

    pub fn rehome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        let input = cx.new(|cx| menu::prompt(PROMPT, window, cx));
        input.update(cx, |input, cx| input.set_value(text, window, cx));

        self._subscription = Self::listen(&input, window, cx);
        self.mic = cx.new(|cx| Mic::new(input.clone(), cx));
        self._mic = Self::hear(&self.mic, window, cx);
        self.input = input;
        cx.notify();
    }
}
