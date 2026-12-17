mod bar;
mod barge;

use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, Task, WeakEntity, Window, div};

use self::bar::Bar;
use self::barge::Barge;
use super::listen::{self, Dictation, Failure};
use super::route;
use super::speak::{self, Speaker};
use crate::chat::Chat;
use crate::motion;
use crate::settings::Settings;
use crate::style::Palette;
use crate::transcript::CALL;
use crate::workspace::MOBILE;

pub const INSTRUCTION: &str = "You are in a spoken voice call. \
Answer in short, natural spoken sentences in the language the user speaks. \
Do not use markdown, lists, tables, links or code unless asked.";

const POLL: Duration = Duration::from_millis(50);

const SPEECH: f32 = 0.02;

const TAIL: Duration = Duration::from_millis(800);

const SILENCE: Duration = Duration::from_millis(1300);

const STARTING: Duration = Duration::from_secs(20);

const NOTICE: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, PartialEq)]
pub enum Mood {
    Listening,
    Thinking,
    Speaking,
    Muted,
}

enum Stage {
    Listening,
    Closing,
    Sending(String),
    Thinking { seen: bool, since: Instant },
    Speaking { since: Instant, barge: Barge },
}

struct Live {
    stage: Stage,
    muted: bool,
    ear: Option<Dictation>,
    speaker: Speaker,
    seen: u64,
    heard: String,
    changed: Instant,
    loud: Instant,
    hushed: Option<Instant>,
    held: Vec<f32>,
    spoken: String,
    check: Option<Task<()>>,
    doubted: bool,
    level: f32,
    _poll: Task<()>,
}

pub struct Call {
    chat: WeakEntity<Chat>,
    live: Option<Live>,
    failed: Option<SharedString>,
    epoch: Instant,
    notice: Task<()>,
}

impl Call {
    pub fn new(chat: WeakEntity<Chat>) -> Self {
        Self {
            chat,
            live: None,
            failed: None,
            epoch: Instant::now(),
            notice: Task::ready(()),
        }
    }

    pub fn shown(cx: &gpui_kit::App) -> bool {
        let ready = super::selected(cx).is_some() || route::remote_ready(cx);

        !MOBILE && speak::AVAILABLE && Settings::get(cx).voice && ready
    }

    pub fn active(&self) -> bool {
        self.live.is_some()
    }

    pub fn start(&mut self, cx: &mut Context<Self>) {
        if self.live.is_some() {
            return;
        }
        self.failed = None;
        let Some(speaker) = Speaker::start() else {
            self.fail(
                "No speech voice is installed. Add one in Windows speech settings.",
                cx,
            );
            return;
        };
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let going = this.update(cx, |this, cx| this.tick(cx));
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        });

        self.live = Some(Live {
            stage: Stage::Listening,
            muted: false,
            ear: None,
            speaker,
            seen: 0,
            heard: String::new(),
            changed: Instant::now(),
            loud: Instant::now(),
            hushed: None,
            held: Vec::new(),
            spoken: String::new(),
            check: None,
            doubted: false,
            level: 0.,
            _poll: poll,
        });
        cx.notify();
    }

    pub fn end(&mut self, cx: &mut Context<Self>) {
        if let Some(live) = self.live.take() {
            live.speaker.stop();
        }
        cx.notify();
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        if let Some(live) = &mut self.live {
            live.muted = !live.muted;
            if live.muted && matches!(live.stage, Stage::Listening | Stage::Closing) {
                live.ear = None;
                live.heard.clear();
                live.stage = Stage::Listening;
            }
            if matches!(live.stage, Stage::Speaking { .. }) {
                live.ear = None;
            }
            cx.notify();
        }
    }

    fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.live = None;
        self.failed = Some(message.into());
        self.notice = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE).await;
            let _ = this.update(cx, |this, cx| {
                this.failed = None;
                cx.notify();
            });
        });
        cx.notify();
    }

    pub fn mood(&self) -> Option<Mood> {
        let live = self.live.as_ref()?;

        Some(match live.stage {
            _ if live.muted => Mood::Muted,
            Stage::Listening | Stage::Closing => Mood::Listening,
            Stage::Sending(_) | Stage::Thinking { .. } => Mood::Thinking,
            Stage::Speaking { .. } => Mood::Speaking,
        })
    }

    pub fn level(&self) -> f32 {
        self.live.as_ref().map_or(0., |live| live.level)
    }

    pub fn muted(&self) -> bool {
        self.live.as_ref().is_some_and(|live| live.muted)
    }

    fn checked(&mut self, echo: bool, cx: &mut Context<Self>) {
        let Some(live) = &mut self.live else {
            return;
        };
        live.check = None;
        let doubted = std::mem::replace(&mut live.doubted, !echo);
        if !echo && doubted && matches!(live.stage, Stage::Speaking { .. }) {
            interrupt(live);
            cx.notify();
        }
    }

    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        let raw = live.ear.as_ref().map_or(0., Dictation::level);
        let target = (raw / 0.12).clamp(0., 1.).sqrt();
        live.level += (target - live.level) * 0.5;

        let outcome = match std::mem::replace(&mut live.stage, Stage::Listening) {
            Stage::Listening => listen(live, false, cx),
            Stage::Closing => listen(live, true, cx),
            Stage::Sending(text) => {
                send(live, text, &self.chat, cx);
                Ok(())
            }
            Stage::Thinking { seen, since } => {
                think(live, seen, since, &self.chat, cx);
                Ok(())
            }
            Stage::Speaking { since, barge } => {
                speaking(live, since, barge, cx);
                Ok(())
            }
        };
        if let Err(failure) = outcome {
            self.fail(message(failure), cx);
            return false;
        }
        cx.notify();

        true
    }
}

fn message(failure: Failure) -> &'static str {
    match failure {
        Failure::Microphone => "No microphone found. Connect one, then start the call again.",
        Failure::Busy => {
            "Microphone unavailable. Close other apps using it, then start the call again."
        }
        failure => failure
            .message()
            .unwrap_or("Cannot listen right now. Try the call again."),
    }
}

fn listen(live: &mut Live, closing: bool, cx: &mut Context<Call>) -> Result<(), Failure> {
    if live.muted {
        return Ok(());
    }
    let Some(ear) = &live.ear else {
        let resolve = route::plan(cx).ok_or(Failure::Model)?;
        let input = Settings::get(cx).microphone.clone();
        live.ear = Some(Dictation::resume(
            resolve,
            input,
            std::mem::take(&mut live.held),
        ));
        live.seen = 0;
        live.heard.clear();
        live.changed = Instant::now();
        live.loud = Instant::now();
        return Ok(());
    };

    if ear.level() > SPEECH {
        live.loud = Instant::now();
    }
    if let Some((seen, text)) = ear.text(live.seen) {
        live.seen = seen;
        live.heard = text;
        live.changed = Instant::now();
    }

    if ear.done() {
        if let Some(failure) = ear.failed() {
            return Err(failure);
        }
        let heard = std::mem::take(&mut live.heard);
        live.ear = None;
        live.stage = match heard.trim() {
            "" => Stage::Listening,
            text => Stage::Sending(text.to_owned()),
        };
        return Ok(());
    }

    let settled = live.changed.elapsed() > SILENCE && live.loud.elapsed() > SILENCE;
    if closing || (!live.heard.trim().is_empty() && settled) {
        ear.stop();
        live.stage = Stage::Closing;
    }

    Ok(())
}

fn send(live: &mut Live, text: String, chat: &WeakEntity<Chat>, cx: &mut Context<Call>) {
    let instruction = Settings::get(cx)
        .voice_instruction
        .clone()
        .unwrap_or_else(|| INSTRUCTION.to_owned());
    let prompt = format!("{text}{}{}{}", CALL.0, instruction.trim(), CALL.1);
    let sent = chat
        .update(cx, |chat, cx| !chat.running() && chat.say(prompt, cx))
        .unwrap_or(false);

    live.stage = if sent {
        Stage::Thinking {
            seen: false,
            since: Instant::now(),
        }
    } else {
        Stage::Sending(text)
    };
}

fn think(
    live: &mut Live,
    seen: bool,
    since: Instant,
    chat: &WeakEntity<Chat>,
    cx: &mut Context<Call>,
) {
    let Ok((running, reply)) = chat.read_with(cx, |chat, _| (chat.running(), chat.spoken_reply()))
    else {
        return;
    };
    if running || (!seen && since.elapsed() < STARTING) {
        live.stage = Stage::Thinking {
            seen: seen || running,
            since,
        };
        return;
    }

    let spoken = speak::spoken(&reply);
    if spoken.is_empty() {
        live.stage = Stage::Listening;
        return;
    }
    live.speaker.say(spoken.clone());
    live.spoken = spoken;
    live.stage = Stage::Speaking {
        since: Instant::now(),
        barge: Barge::default(),
    };
}

fn speaking(live: &mut Live, since: Instant, mut barge: Barge, cx: &mut Context<Call>) {
    if live.speaker.speaking() || since.elapsed() <= POLL * 4 {
        live.hushed = None;
    } else if live.hushed.get_or_insert_with(Instant::now).elapsed() > TAIL {
        live.hushed = None;
        live.ear = None;
        live.check = None;
        live.doubted = false;
        return;
    }
    live.stage = Stage::Speaking { since, barge };
    if live.muted {
        return;
    }
    let Some(ear) = &live.ear else {
        live.ear = Some(Dictation::meter(Settings::get(cx).microphone.clone()));
        return;
    };

    let loud = barge.hear(ear.level());
    live.stage = Stage::Speaking { since, barge };
    if !loud || !live.speaker.audible() || live.check.is_some() {
        return;
    }
    let Some((model, folder)) = super::selected(cx) else {
        interrupt(live);
        return;
    };
    let (samples, rate) = ear.recent();
    let spoken = live.spoken.clone();
    live.check = Some(cx.spawn(async move |this, cx| {
        let echo = cx
            .background_spawn(async move {
                let heard = listen::once(&folder, model, &samples, rate);
                let echo = heard
                    .as_deref()
                    .is_some_and(|heard| barge::echo(heard, &spoken));
                log::debug!("barge check heard {heard:?}, echo {echo}");

                echo
            })
            .await;
        let _ = this.update(cx, |this, cx| this.checked(echo, cx));
    }));
}

fn interrupt(live: &mut Live) {
    if let Some(ear) = live.ear.take() {
        live.held = ear.held();
    }
    live.speaker.stop();
    live.check = None;
    live.doubted = false;
    live.stage = Stage::Listening;
}

impl Render for Call {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = Self::shown(cx);
        let id = cx.entity_id().as_u64() as usize;
        let phases = motion::presence_by(
            SharedString::from(format!("call/{id}")),
            shown.then_some((self.active(), self.active())),
            window,
            cx,
        );
        let failed = motion::presence(
            SharedString::from(format!("call-failed/{id}")),
            self.failed.clone().filter(|_| shown),
            window,
            cx,
        );
        if self.active() && !cx.reduce_motion() && window.is_window_active() {
            window.request_animation_frame();
        }
        let palette = Palette::of(cx);
        let danger = palette.danger;

        h_flex()
            .gap_2()
            .items_center()
            .child(motion::slot(failed, |text| {
                div()
                    .text_sm()
                    .text_color(danger)
                    .child(text.clone())
                    .into_any_element()
            }))
            .child(motion::slot(phases, |active| {
                if *active {
                    self.render_bar(cx)
                } else {
                    self.render_button(cx)
                }
            }))
    }
}

impl Call {
    fn render_button(&self, cx: &mut Context<Self>) -> AnyElement {
        button("call")
            .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
            .into_any_element()
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        Bar::new(cx.entity(), self.epoch).into_any_element()
    }
}

fn button(id: &'static str) -> Button {
    Button::new(id)
        .primary()
        .small()
        .icon(Icon::new(IconName::AudioLines))
        .rounded_full()
        .cursor_pointer()
}

pub fn launcher<T: 'static>(
    id: &'static str,
    window: &mut Window,
    cx: &mut Context<T>,
    start: fn(&mut T, &mut Context<T>),
) -> gpui_kit::Div {
    let shown = Call::shown(cx);
    let mut start = Some(cx.listener(move |this, _, _, cx| start(this, cx)));

    motion::slot(
        motion::presence(id, shown.then_some(()), window, cx),
        |_| {
            let button = button(id);

            match start.take() {
                Some(start) => button.on_click(start),
                None => button,
            }
            .into_any_element()
        },
    )
}
