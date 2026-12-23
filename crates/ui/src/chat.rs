mod ask;
mod attach;
mod blocks;
mod call;
mod composer;
mod draft;
mod early;
mod find;
mod latest;
mod memo;
mod mention;
mod opening;
mod outbox;
mod pictures;
mod place;
mod rail;
mod seek;
mod shells;
mod slash;
mod subagents;
mod tilde;
mod title;
mod tool;
mod viewer;
mod work;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use acp_room::event::{Down, Event, Participant};
use acp_room::link::RoomSender;
use agent_client_protocol::v1::schema::{SessionConfigId, SessionConfigOptionValue, SessionUpdate};
use atrix_client::{Remote, SessionEntry};
use futures::channel::oneshot;
use futures::{FutureExt, StreamExt};
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, AnyElement, App, AsyncApp, Context, Entity, EventEmitter, ExternalPaths,
    FocusHandle, Focusable, FollowMode, ListAlignment, ListState, MouseButton, MouseDownEvent,
    Pixels, SharedString, Subscription, Task, WeakEntity, Window, div, px, rems,
};

use self::ask::Answers;
use self::attach::Attachment;
use self::find::Find;
pub use self::opening::Birth;
use self::opening::{Frames, begin, open, settle};
use self::outbox::Outbox;
pub use self::place::Place;
use self::rail::Marker;
use self::seek::Seek;

use self::subagents::Subagents;
use self::title::Naming;
use crate::autoscroll::{self, Autoscroll};
use crate::compose::suggest::Suggest;
use crate::settings::Settings;
use crate::style::Palette;
use crate::transcript::Transcript;
use crate::voice::call::Call;
use crate::voice::mic::Mic;
use crate::workspace::MOBILE;
use crate::{Profile, spawn};
use crate::{menu, motion, options};

const CHROME: f32 = 72.;

const FIND: f32 = 48.;

const FOLLOW: Duration = Duration::from_secs(3);

const SETTLE: Duration = Duration::from_millis(150);

const RELOAD_LIMIT: Duration = Duration::from_secs(20);

const OPEN_LIMIT: Duration = Duration::from_secs(3);

const BATCH: usize = 4096;

const TICK: Duration = Duration::from_secs(1);

pub enum ChatEvent {
    Failed,
    Back,
    Closed,
    Renamed,
    Titled,
    PopOut,
    Sent,
}

pub struct Chat {
    remote: Remote,
    mcp: bool,
    entry: SessionEntry,
    room: Option<RoomSender>,
    failed: Option<SharedString>,
    transcript: Transcript,
    input: Entity<TextareaState>,
    list: ListState,
    blocks: Vec<usize>,
    extent: usize,
    markers: Rc<Vec<Marker>>,
    generation: u64,
    stamp: Option<String>,
    heard: Instant,
    reloading: bool,
    reload_cost: Duration,
    scales: (f32, f32),
    seek: Option<Seek>,
    attachments: Vec<Attachment>,
    numbered: usize,
    open: HashSet<usize>,
    expanded: HashSet<String>,
    earlier: HashMap<usize, usize>,
    answers: Answers,
    back: bool,
    shared: bool,
    resting: bool,
    fit: Option<(Pixels, Instant)>,
    place: Place,
    opened: Option<Instant>,
    partial: bool,
    born: HashMap<usize, Instant>,
    autoscroll: Option<Autoscroll>,
    rail_scroll: Option<Autoscroll>,
    launch: Option<(Pixels, Instant)>,
    work: Entity<work::WorkState>,
    memo: memo::Memo,
    pictures: pictures::Pictures,
    marker_scroll: gpui_kit::ScrollHandle,
    wheeled: Rc<Cell<bool>>,
    drift: latest::Drift,
    slash: Suggest,
    queued: Option<(String, Vec<Attachment>)>,
    previewed: bool,
    stirred: bool,
    mentions: mention::Mentions,
    outbox: Outbox,
    last_agent: Option<usize>,
    started: Option<Instant>,
    paused: Option<Instant>,
    ticker: Task<()>,
    naming: Option<Naming>,
    retitling: bool,
    title_failed: Option<SharedString>,
    find: Option<Find>,
    anchor: FocusHandle,
    mic: Entity<Mic>,
    call: Entity<Call>,
    kept: Task<()>,
    reviving: Vec<String>,
    subagents: Subagents,
    viewer: Option<viewer::Viewer>,
    _subscription: Subscription,
    _intercept: Subscription,
    _mic: [Subscription; 2],
}

impl EventEmitter<ChatEvent> for Chat {}

impl Chat {
    pub fn new(
        remote: Remote,
        entry: SessionEntry,
        birth: Option<Birth>,
        mcp: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| menu::prompt(place::PROMPT, window, cx));
        let subscription = Self::listen(&input, window, cx);
        let mic = cx.new(|cx| Mic::new(input.clone(), cx));
        let weak = cx.entity().downgrade();
        let call = cx.new(|_| Call::new(weak));
        let heard_mic = Self::hear(&mic, window, cx);
        let chat = cx.entity().downgrade();
        let intercept = cx.intercept_keystrokes(move |event, window, cx| {
            let _ = chat.update(cx, |this, cx| this.intercept(event, window, cx));
        });

        let wheeled = Rc::new(Cell::new(false));
        let me = cx.global::<Profile>().me.clone();
        let attach = mcp || Settings::get(cx).atrix_mcp;
        let (made, options) = birth.map(|birth| (birth.made, birth.options)).unzip();
        let limit = if made.is_some() {
            Duration::ZERO
        } else {
            Self::glance(remote.clone(), entry.clone(), cx);
            OPEN_LIMIT
        };
        let opened = spawn(cx, begin(made, remote.clone(), entry.clone(), me, attach));

        cx.spawn(async move |this, cx| {
            let frames = match opened.await {
                Ok(Ok((entry, room, frames))) => {
                    let _ = this.update(cx, |this, cx| {
                        this.room = Some(room);
                        this.settle_in(entry, cx);
                        if let Some((text, attachments)) = this.queued.take() {
                            this.post(text, attachments, cx);
                        }
                        cx.notify();
                    });
                    frames
                }
                Ok(Err(error)) => {
                    log::warn!("cannot open session: {error:#}");
                    let _ = this.update(cx, |this, cx| {
                        this.failed = Some(
                            "Cannot open this session. Make sure its harness is installed.".into(),
                        );
                        cx.emit(ChatEvent::Failed);
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };

            let (staged, frames) = settle(frames, limit, cx).await;
            let swapped = this.update(cx, |this, cx| {
                // reading an old session must not change the model of the next new one
                if !Settings::get(cx).options.contains_key(&this.entry.harness) {
                    Settings::remember(&this.entry.harness, &staged.options, cx);
                }
                this.adopt(staged, cx);
                this.opened = Some(Instant::now());
            });
            if swapped.is_ok() {
                Self::follow(this, frames, 0, cx).await;
            }
        })
        .detach();
        Self::watch(cx);
        cx.on_release(Self::forget).detach();

        let mut chat = Self {
            remote,
            mcp,
            entry,
            room: None,
            failed: None,
            transcript: Transcript::offering(options.unwrap_or_default()),
            input,
            list: {
                let list = ListState::new(0, ListAlignment::Top, px(1000.));
                list.set_follow_mode(FollowMode::Tail);
                let wheeled = wheeled.clone();
                list.set_scroll_handler(move |_, _, _| wheeled.set(true));
                list
            },
            blocks: Vec::new(),
            extent: 0,
            markers: Rc::default(),
            generation: 0,
            stamp: None,
            heard: Instant::now(),
            reloading: false,
            reload_cost: Duration::ZERO,
            scales: (1., 1.),
            seek: None,
            attachments: Vec::new(),
            numbered: 0,
            open: HashSet::new(),
            expanded: HashSet::new(),
            earlier: HashMap::new(),
            answers: Answers::default(),
            back: false,
            shared: false,
            resting: false,
            fit: None,
            place: Place::Fixed,
            opened: None,
            partial: false,
            born: HashMap::new(),
            autoscroll: None,
            rail_scroll: None,
            launch: None,
            work: cx.new(|_| work::WorkState::default()),
            memo: memo::Memo::default(),
            pictures: pictures::Pictures::default(),
            marker_scroll: gpui_kit::ScrollHandle::new(),
            wheeled,
            drift: latest::Drift::default(),
            slash: Suggest::default(),
            queued: None,
            previewed: false,
            stirred: false,
            mentions: mention::Mentions::default(),
            outbox: Outbox::default(),
            last_agent: None,
            started: None,
            paused: None,
            ticker: Task::ready(()),
            naming: None,
            retitling: false,
            title_failed: None,
            find: None,
            anchor: cx.focus_handle(),
            mic,
            call,
            kept: Task::ready(()),
            reviving: Vec::new(),
            subagents: Subagents::default(),
            viewer: None,
            _subscription: subscription,
            _intercept: intercept,
            _mic: heard_mic,
        };
        chat.restore(window, cx);

        chat
    }

    async fn follow(
        this: WeakEntity<Self>,
        mut frames: Frames,
        generation: u64,
        cx: &mut AsyncApp,
    ) {
        while let Some(frame) = frames.next().await {
            let mut batch = vec![frame];
            while batch.len() < BATCH {
                match frames.next().now_or_never() {
                    Some(Some(frame)) => batch.push(frame),
                    _ => break,
                }
            }
            let current = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return false;
                }
                this.receive(batch, cx);

                true
            });
            if !matches!(current, Ok(true)) {
                break;
            }
        }
    }

    fn receive(&mut self, batch: Vec<Down>, cx: &mut Context<Self>) {
        self.heard = Instant::now();
        let mut configured = false;
        let mut ended = false;

        let staffed = !self.transcript.agents.is_empty();
        for frame in batch {
            let ours = self.transcript.running;
            configured |= matches!(
                &frame,
                Down::Envelope(envelope) if matches!(
                    envelope.event,
                    Event::AgentUpdate {
                        update: SessionUpdate::ConfigOptionUpdate(_),
                        ..
                    }
                )
            );
            self.transcript.apply(frame);
            let running = self.transcript.running;
            if ours || running {
                self.stamp = None;
            }
            if running && !ours {
                self.started = Some(Instant::now());
                self.paused = None;
                self.tick(cx);
            }
            if !running {
                self.started = None;
                self.paused = None;
            }
            ended |= ours && !running;
        }
        if configured || staffed == self.transcript.agents.is_empty() {
            self.stamp = None;
            self.stirred = false;
        }
        if std::mem::take(&mut self.transcript.released) {
            self.reload(self.stamp.clone().unwrap_or_default(), cx);
        }
        self.hold_clock();
        self.announce(cx);

        if configured {
            Settings::remember(&self.entry.harness, &self.transcript.options, cx);
        }
        self.relist();
        self.threads_changed(cx);
        if ended {
            self.flush(cx);
        }
        cx.notify();
    }

    fn announce(&mut self, cx: &mut Context<Self>) {
        let Some(title) = self.transcript.title.take() else {
            return;
        };
        let replayed = self.transcript.since.is_none() && self.entry.title.is_some();
        if replayed || self.retitling || self.entry.title.as_ref() == Some(&title) {
            return;
        }

        self.entry.title = Some(title);
        cx.emit(ChatEvent::Titled);
    }

    fn hold_clock(&mut self) {
        let waiting = self.started.is_some() && self.pending().is_some();
        self.paused = match (self.paused, waiting) {
            (None, true) => Some(Instant::now()),
            (Some(since), false) => {
                if let Some(started) = &mut self.started {
                    *started += since.elapsed();
                }
                None
            }
            (paused, _) => paused,
        };
    }

    fn worked(&self) -> Duration {
        self.started.map_or(Duration::ZERO, |started| {
            self.paused
                .unwrap_or_else(Instant::now)
                .saturating_duration_since(started)
        })
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        self.ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let running = this.update(cx, |this, cx| {
                    cx.notify();
                    this.transcript.running && !this.resting
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        });
    }

    // a harness CLI in a terminal writes the same session, and only reloading the transcript shows its turns
    fn watch(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FOLLOW).await;
                let visible = cx.update(crate::visible);
                let asked = match this.update(cx, |this, cx| this.ask_stamp(visible, cx)) {
                    Ok(asked) => asked,
                    Err(_) => break,
                };
                let Some(asked) = asked else {
                    continue;
                };
                let Ok(Ok(stamp)) = asked.await else {
                    continue;
                };
                if this.update(cx, |this, cx| this.compare(stamp, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn idle(&self) -> bool {
        self.room.is_some()
            && !self.resting
            && !self.reloading
            && !self.retitling
            && !self.transcript.running
            && !self.transcript.mirrored
            && self.transcript.tasks.running().next().is_none()
            && self.heard.elapsed() >= FOLLOW.max(self.reload_cost * 2)
    }

    fn ask_stamp(
        &self,
        visible: bool,
        cx: &Context<Self>,
    ) -> Option<oneshot::Receiver<anyhow::Result<String>>> {
        (visible && self.idle()).then(|| {
            let remote = self.remote.clone();
            let entry = self.entry.clone();
            spawn(cx, async move { remote.stamp(&entry).await })
        })
    }

    fn compare(&mut self, stamp: String, cx: &mut Context<Self>) {
        if stamp.is_empty() || !self.idle() {
            return;
        }
        match &self.stamp {
            None => self.stamp = Some(stamp),
            Some(known) if *known == stamp => {}
            Some(_) => self.reload(stamp, cx),
        }
    }

    fn reload(&mut self, stamp: String, cx: &mut Context<Self>) {
        self.reloading = true;
        self.stamp = Some(stamp);
        self.room = None;
        self.generation += 1;
        let generation = self.generation;
        let started = Instant::now();
        let remote = self.remote.clone();
        let entry = self.entry.clone();
        let me = self.me(cx);
        let mcp = self.mcp || Settings::get(cx).atrix_mcp;
        let opened = spawn(cx, async move {
            remote.close(&entry).await?;
            open(remote, entry, me, mcp).await
        });

        cx.spawn(async move |this, cx| {
            let (room, frames) = match opened.await {
                Ok(Ok(opened)) => opened,
                result => {
                    if let Ok(Err(error)) = &result {
                        log::warn!("cannot reload session: {error:#}");
                    }
                    let reason: SharedString =
                        "Cannot reload this session. Reopen it to try again.".into();
                    let _ = this.update(cx, |this, cx| {
                        this.reloading = false;
                        this.failed = Some(reason);
                        cx.notify();
                    });
                    return;
                }
            };

            let (staged, frames) = settle(frames, RELOAD_LIMIT, cx).await;
            let swapped = this.update(cx, |this, cx| {
                this.room = Some(room);
                this.swap(staged, cx);
                this.reloading = false;
                this.reload_cost = started.elapsed();
            });
            if swapped.is_ok() {
                Self::follow(this, frames, generation, cx).await;
            }
        })
        .detach();
    }

    fn swap(&mut self, staged: Transcript, cx: &mut Context<Self>) {
        self.transcript = staged;
        self.memo = memo::Memo::default();
        if self.entry.title.is_some() {
            self.transcript.title = None;
        }
        self.announce(cx);
        self.started = (self.transcript.since).filter(|_| self.transcript.running);
        self.paused = None;
        self.hold_clock();
        if self.started.is_some() {
            self.tick(cx);
        }
        self.relist();
        self.threads_changed(cx);
        self.heard = Instant::now();
        self.flush(cx);
        cx.notify();
    }

    pub fn key(&self) -> (String, String, String) {
        (
            self.remote.id.to_string(),
            self.entry.harness.clone(),
            self.entry.id.clone(),
        )
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        let remote = self.remote.clone();
        let entry = self.entry.clone();
        let closed = spawn(cx, async move { remote.close(&entry).await });

        cx.spawn(async move |this, cx| {
            let failed = match closed.await {
                Ok(Ok(())) => None,
                Ok(Err(error)) => {
                    log::warn!("cannot close session: {error:#}");
                    Some("Cannot close this session. Check the connection and try again.")
                }
                Err(_) => return,
            };
            let _ = this.update(cx, |this, cx| match failed {
                Some(message) => {
                    this.failed = Some(message.into());
                    cx.notify();
                }
                None => cx.emit(ChatEvent::Closed),
            });
        })
        .detach();
    }

    pub fn failed(&self) -> bool {
        self.failed.is_some()
    }

    pub fn sync(&mut self, sessions: &[SessionEntry]) {
        if self.retitling {
            return;
        }
        if let Some(entry) = sessions
            .iter()
            .find(|entry| entry.harness == self.entry.harness && entry.id == self.entry.id)
            && entry.title.is_some()
        {
            self.entry.title.clone_from(&entry.title);
        }
    }

    pub fn set_shared(&mut self, shared: bool, cx: &mut Context<Self>) {
        let shared = shared && self.place != Place::Window;
        if self.shared != shared {
            self.shared = shared;
            cx.notify();
        }
    }

    pub fn composing(&self, window: &Window, cx: &App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
    }

    pub fn render_shared_composer(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::of(cx);

        div()
            .w_full()
            .px_4()
            .child(
                div()
                    .relative()
                    .w_full()
                    .children(self.render_commands(true, window, cx))
                    .child(self.render_composer(&palette, window, cx)),
            )
            .into_any_element()
    }

    pub fn set_back(&mut self, back: bool, cx: &mut Context<Self>) {
        if self.back != back {
            self.back = back;
            cx.notify();
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn me(&self, cx: &Context<Self>) -> String {
        self.transcript
            .me
            .clone()
            .unwrap_or_else(|| cx.global::<Profile>().me.clone())
    }

    fn agent(&self) -> String {
        self.transcript
            .agents
            .first()
            .cloned()
            .unwrap_or_else(|| self.entry.harness.clone())
    }

    fn configure(&mut self, option: String, value: String, default: bool, cx: &mut Context<Self>) {
        if default {
            Settings::set_default(&self.entry.harness, &option, &value, cx);
        }
        let Some(room) = &self.room else {
            return;
        };

        self.transcript.options = self.offered(cx);
        let offered = Arc::make_mut(&mut self.transcript.options);
        options::choose(offered, &option, &value);
        room.send(Event::Configure {
            by: self.me(cx),
            agent: self.agent(),
            option: SessionConfigId::new(option),
            value: SessionConfigOptionValue::from(value.as_str()),
        });
        cx.notify();
    }

    fn send(&mut self, now: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_owned();
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }

        let text = self.forward(text, cx);
        let attachments = std::mem::take(&mut self.attachments);
        cx.emit(ChatEvent::Sent);
        if now && self.transcript.holds() {
            self.outbox.defer(text, attachments);
            self.cancel(cx);
        } else if self.transcript.holds()
            || self.room.is_none()
            || self.partial
            || !self.outbox.is_empty()
        {
            if now {
                self.outbox.defer(text, attachments);
            } else {
                self.outbox.push(text, attachments);
            }
            self.flush(cx);
        } else {
            self.post(text, attachments, cx);
            self.numbered = 0;
        }
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.keep(cx);
        cx.notify();
    }

    fn post(&mut self, text: String, attachments: Vec<Attachment>, cx: &mut Context<Self>) {
        if text.is_empty() && attachments.is_empty() {
            return;
        }
        if !self.mentions_ready(&attachments, cx) {
            self.outbox.defer(text, attachments);
            cx.notify();
            return;
        }

        if self.transcript.running {
            self.outbox.steer(text.clone(), attachments.clone());
        } else {
            self.outbox.settle();
        }
        let agent = self.agent();
        let content = std::iter::once(format!("@{agent} {text}").into())
            .chain(
                attachments
                    .into_iter()
                    .flat_map(|attachment| self.blocks_of(attachment, cx)),
            )
            .collect::<Vec<_>>();
        let Some(room) = &self.room else {
            return;
        };
        if !self.transcript.running && !std::mem::take(&mut self.previewed) {
            self.transcript.expect(&content);
        }
        room.send(Event::Message {
            from: Participant::Human(self.me(cx)),
            content,
        });
        self.relist();
        self.seek_end(cx);
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(room) = &self.room {
            room.send(Event::Cancel { by: self.me(cx) });
            self.transcript.stopping = self.transcript.running;
        }
    }

    fn scroll(&mut self, window: &mut Window) {
        self.seek = self.seek.and_then(|seek| seek.step(&self.list, window));

        if let Some(state) = self.autoscroll.as_mut() {
            let current = -self.list.scroll_px_offset_for_scrollbar().y;
            let max = self.list.max_offset_for_scrollbar().y;
            let delta = state.step(window);
            self.list
                .scroll_by(delta.clamp(-current, (max - current).max(px(0.))));
        }
        seek::hold_tail(&self.list, self.wheeled.take() || self.autoscroll.is_some());
        if let Some(state) = self.rail_scroll.as_mut() {
            autoscroll::scroll(&self.marker_scroll, state.step(window));
        }
    }
}

impl Render for Chat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_notes(window, cx);
        let settings = Settings::get(cx);
        let scales = (settings.ui_scale(), settings.text_scale());
        if scales != self.scales {
            self.scales = scales;
            self.list.remeasure();
        }
        self.scroll(window);
        self.sync_auto_diff(cx);

        let palette = Palette::of(cx);
        let floating = self.floating();
        let headed = self.place != Place::Window && !floating;
        let header = motion::presence("chat-header", headed.then_some(()), window, cx);
        let header = motion::band(header, |_| {
            self.render_header(&palette, window, cx).into_any_element()
        });
        let chrome = motion::presence("chat-chrome", floating.then_some(()), window, cx);
        let chrome = motion::slot(chrome, |_| self.render_chrome(&palette, window, cx));
        let transcript = self.render_view(&palette, window, cx);
        let rail = self.render_rail(&palette, window, cx);
        let commands = self.render_commands(!self.shared, window, cx);
        self.arm_tuck(cx);
        let outbox = self.render_outbox(&palette, window, cx);
        let tree = self.render_tree(&palette, window, cx);
        let finder = self.render_find(&palette, window, cx);
        let latest = self.render_latest(&palette, window, cx);
        let autoscroll = autoscroll::overlay(
            "autoscroll",
            self.autoscroll.as_ref(),
            cx.entity().downgrade(),
            |this| &mut this.autoscroll,
            &palette,
            window,
            cx,
        );
        let rail_scroll = autoscroll::overlay(
            "rail-autoscroll",
            self.rail_scroll.as_ref(),
            cx.entity().downgrade(),
            |this| &mut this.rail_scroll,
            &palette,
            window,
            cx,
        );
        let ask = self
            .pending()
            .and_then(|index| Some((index, self.transcript.items.get(index)?.clone())));
        let docked = motion::presence_by(
            "dock",
            (ask.is_some() || !self.shared).then(|| (ask.as_ref().map(|(index, _)| *index), ask)),
            window,
            cx,
        );

        v_flex()
            .relative()
            .size_full()
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.attach(attach::files(paths), window, cx);
            }))
            .child(div().absolute().size_0().track_focus(&self.anchor))
            .children(self.render_viewer(window, cx))
            .children(autoscroll)
            .children(rail_scroll)
            .child(header)
            .child(tree)
            .child(
                div()
                    .id("transcript")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            this.autoscroll = Some(Autoscroll::new(event.position));
                            cx.notify();
                        }),
                    )
                    .child(self.fitted(transcript))
                    .children(rail)
                    .child(latest)
                    .child(finder)
                    .with_spring(
                        "find-room",
                        motion::spring(self.find.is_some()),
                        move |area, phase| {
                            let chrome = if floating { CHROME } else { 0. };
                            area.pt(px(chrome + FIND * phase.0))
                        },
                    ),
            )
            .child(motion::fly(
                self.launch,
                div()
                    .w_full()
                    .max_w(rems(if self.back { 47.75 } else { 48. }))
                    .mx_auto()
                    .when(self.back, |column| column.pl_3())
                    .when(!self.back, |column| column.pl_4())
                    .map(|column| if MOBILE { column.pr_3() } else { column.pr_8() })
                    .flex_none()
                    .pb_2()
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .children(commands)
                            .child(outbox)
                            .child(motion::dock(docked, |ask| match ask {
                                Some((index, item)) => {
                                    self.render_ask(*index, item, &palette, window, cx)
                                }
                                None => self.render_composer(&palette, window, cx),
                            })),
                    ),
            ))
            .child(div().absolute().top_0().left_0().right_0().child(chrome))
    }
}
