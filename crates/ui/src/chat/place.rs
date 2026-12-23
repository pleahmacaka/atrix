use std::time::{Duration, Instant};

use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, Entity, Pixels, Subscription, Window, div, relative};

use super::Chat;
use super::memo::Memo;
use crate::touch::MOBILE;
use crate::voice::mic::{Mic, MicEvent};
use crate::{menu, spawn};

pub(super) const PROMPT: &str = "Ask anything";

const FITTED: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Fixed,
    Pane,
    Window,
}

impl Chat {
    pub(super) fn floating(&self) -> bool {
        self.place != Place::Window && (self.back || MOBILE)
    }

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
                this.stir(cx);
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

    // the agent of an opened session starts on the first keystroke, so it is ready by the time of the send
    fn stir(&mut self, cx: &Context<Self>) {
        let awake = self.stirred || !self.transcript.agents.is_empty();
        if awake || self.room.is_none() || self.input.read(cx).value().trim().is_empty() {
            return;
        }

        self.stirred = true;
        let remote = self.remote.clone();
        let entry = self.entry.clone();
        drop(spawn(cx, async move {
            if let Err(error) = remote.wake(&entry).await {
                log::warn!("cannot start the agent early: {error:#}");
            }
        }));
    }

    pub fn wake(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.resting) {
            return;
        }

        if self.transcript.running {
            self.tick(cx);
        }
        self.poll_threads(cx);
    }

    pub fn rest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.resting = true;
        self.memo = Memo::default();
        if self.call.read(cx).active() {
            self.call.update(cx, |call, cx| call.end(cx));
        }
        if self.mic.read(cx).active() {
            let input = self.input.clone();
            self.mic = cx.new(|cx| Mic::new(input, cx));
            self._mic = Self::hear(&self.mic, window, cx);
        }
    }

    pub fn fit(&mut self, width: Option<Pixels>, cx: &mut Context<Self>) {
        if self.fit.map(|(known, _)| known) != width {
            self.fit = width.map(|width| (width, Instant::now()));
            cx.notify();
        }
    }

    pub(super) fn fitted(&self, transcript: AnyElement) -> Div {
        let area = div().relative().size_full();
        let fit = self.fit.filter(|(_, since)| since.elapsed() < FITTED);
        let Some((width, _)) = fit else {
            return area.child(transcript);
        };

        area.overflow_hidden().child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(0.5))
                .ml(-width / 2.)
                .w(width)
                .child(transcript),
        )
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
