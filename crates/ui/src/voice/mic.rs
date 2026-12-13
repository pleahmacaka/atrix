use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::InputState;
use gpui_kit::component::{ActiveTheme, Icon, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, SharedString, Subscription, Task, Window, div, px};

use super::listen::{Dictation, Failure};
use crate::settings::Settings;
use crate::workspace::MOBILE;
use crate::{Profile, motion};

const POLL: Duration = Duration::from_millis(50);

const LOUD: f32 = 0.12;

#[derive(Clone, Copy, PartialEq)]
enum State {
    Idle,
    Recording,
    Finishing,
}

pub struct Mic {
    input: Entity<InputState>,
    dictation: Option<Dictation>,
    anchor: usize,
    written: usize,
    lead: bool,
    seen: u64,
    level: f32,
    failed: Option<SharedString>,
    poll: Task<()>,
    _intercept: Subscription,
}

impl Mic {
    pub fn new(input: Entity<InputState>, cx: &mut Context<Self>) -> Self {
        let mic = cx.entity().downgrade();
        let intercept = cx.intercept_keystrokes(move |event, _, cx| {
            if event.keystroke.key != "escape" || event.keystroke.modifiers.modified() {
                return;
            }
            if mic.update(cx, |this, cx| this.stop(cx)).unwrap_or(false) {
                cx.stop_propagation();
            }
        });

        Self {
            input,
            dictation: None,
            anchor: 0,
            written: 0,
            lead: false,
            seen: 0,
            level: 0.,
            failed: None,
            poll: Task::ready(()),
            _intercept: intercept,
        }
    }

    pub fn error(&self) -> Option<SharedString> {
        self.failed.clone()
    }

    fn state(&self) -> State {
        match &self.dictation {
            None => State::Idle,
            Some(dictation) if dictation.stopping() => State::Finishing,
            Some(_) => State::Recording,
        }
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.state() {
            State::Idle => self.start(window, cx),
            State::Recording => {
                self.stop(cx);
            }
            State::Finishing => {}
        }
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ready = (cx.global::<Profile>().data_dir.as_deref()).and_then(super::ready);
        let Some((model, folder)) = ready else {
            self.failed = Some(Failure::Model.message().into());
            cx.notify();
            return;
        };

        let input = self.input.read(cx);
        let cursor = input.cursor();
        let before = input.value().get(..cursor).unwrap_or_default().to_owned();
        self.anchor = cursor;
        self.written = 0;
        self.lead = before
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace());
        self.seen = 0;
        self.level = 0.;
        self.failed = None;
        self.dictation = Some(Dictation::start(folder, model));
        self.input.update(cx, |input, cx| input.focus(window, cx));
        self.poll = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let going = this.update_in(cx, |this, window, cx| this.pull(window, cx));
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        });
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) -> bool {
        match &self.dictation {
            Some(dictation) if !dictation.stopping() => {
                dictation.stop();
                cx.notify();
                true
            }
            _ => false,
        }
    }

    fn pull(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(dictation) = &self.dictation else {
            return false;
        };
        let target = (dictation.level() / LOUD).clamp(0., 1.).sqrt();
        let done = dictation.done();
        let failed = dictation.failed();
        let text = dictation.text(self.seen);
        self.level += (target - self.level) * 0.5;

        if let Some((seen, text)) = text {
            self.seen = seen;
            self.write(&text, window, cx);
        }
        if done {
            let end = self.anchor + self.written;
            self.input.update(cx, |input, cx| {
                let end = end.min(input.value().len());
                input.set_selected_range(end..end, cx);
            });
            self.failed = failed.map(|failure| failure.message().into());
            self.dictation = None;
            self.level = 0.;
        }
        cx.notify();

        !done
    }

    fn write(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = match (self.lead, text.is_empty()) {
            (true, false) => format!(" {text}"),
            _ => text.to_owned(),
        };
        let (anchor, written, length) = (self.anchor, self.written, text.len());

        self.input.update(cx, |input, cx| {
            let total = input.value().len();
            let start = anchor.min(total);
            input.set_selected_range(start..(start + written).min(total), cx);
            input.replace(text, window, cx);
            input.set_selected_range(start..start + length, cx);
        });
        self.written = length;
    }

    fn button(&self, state: State, cx: &mut Context<Self>) -> AnyElement {
        let toggle = cx.listener(|this, _, window, cx| this.toggle(window, cx));

        match state {
            State::Idle => Button::new("mic")
                .ghost()
                .small()
                .icon(Icon::new(IconName::Mic))
                .rounded_full()
                .cursor_pointer()
                .on_click(toggle)
                .into_any_element(),
            State::Recording | State::Finishing => {
                let grow = if cx.reduce_motion() {
                    3.
                } else {
                    2. + 5. * self.level
                };
                let ring = div()
                    .absolute()
                    .top(px(-grow))
                    .left(px(-grow))
                    .right(px(-grow))
                    .bottom(px(-grow))
                    .rounded_full()
                    .border_2()
                    .border_color(cx.theme().primary.opacity(0.25 + 0.5 * self.level));

                div()
                    .relative()
                    .when(state == State::Recording, |slot| slot.child(ring))
                    .child(
                        Button::new("mic-stop")
                            .primary()
                            .small()
                            .icon(Icon::new(IconName::Mic))
                            .rounded_full()
                            .loading(state == State::Finishing)
                            .cursor_pointer()
                            .on_click(toggle),
                    )
                    .into_any_element()
            }
        }
    }
}

impl Render for Mic {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let installed = (cx.global::<Profile>().data_dir.as_deref()).and_then(super::ready);
        let shown = !MOBILE && Settings::get(cx).voice && installed.is_some();
        let state = self.state();
        let phases = motion::presence_by(
            "mic",
            shown.then_some((state == State::Idle, state)),
            window,
            cx,
        );

        motion::slot(phases, |state| self.button(*state, cx))
    }
}
