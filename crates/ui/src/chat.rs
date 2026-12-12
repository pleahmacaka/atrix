use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use acp_room::event::{Down, Event, Participant};
use acp_room::link::RoomSender;
use agent_client_protocol::v1::schema::{
    ContentBlock, CreateElicitationResponse, ElicitationAcceptAction, ElicitationAction,
    ElicitationContentValue, EmbeddedResource, EmbeddedResourceResource, ImageContent,
    RequestPermissionOutcome, ResourceLink, SelectedPermissionOutcome, SessionConfigId,
    SessionConfigOptionValue, SessionUpdate, TextResourceContents, ToolCallStatus,
};
use anyhow::Context as _;
use atrix_client::{Remote, SessionEntry};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use futures::future::{Either, select};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::shimmer::ShimmerText;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Disableable, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, AnyElement, AsyncApp, ClipboardEntry, ClipboardItem, Context, Entity,
    EventEmitter, ExternalPaths, Focusable, FollowMode, Image, ImageFormat, KeystrokeEvent,
    ListAlignment, ListOffset, ListState, MouseButton, MouseDownEvent, PathPromptOptions,
    ScrollHandle, SharedString, Subscription, WeakEntity, Window, div, list, px, relative, rems,
};

use crate::autoscroll::Autoscroll;
use crate::settings::Settings;
use crate::smooth::Smooth;
use crate::style::{Palette, badge};
use crate::transcript::{Field, Item, SlashCommand, Transcript, tidy};
use crate::workspace::header;
use crate::{Profile, spawn};
use crate::{menu, motion, options};

const LABEL_WIDTH: f32 = 14.;

const LABEL_STAGGER: f32 = 0.035;

const LABEL_STAGGER_MAX: f32 = 0.45;

const ATTACHMENT_LIMIT: u64 = 20 * 1024 * 1024;

const HISTORY: Duration = Duration::from_millis(800);

const FOLLOW: Duration = Duration::from_secs(3);

const SETTLE: Duration = Duration::from_millis(400);

const RELOAD_LIMIT: Duration = Duration::from_secs(20);

type Frames = mpsc::UnboundedReceiver<Down>;

pub enum ChatEvent {
    Back,
    Closed,
}

pub struct Chat {
    remote: Remote,
    entry: SessionEntry,
    room: Option<RoomSender>,
    failed: Option<SharedString>,
    transcript: Transcript,
    input: Entity<InputState>,
    list: ListState,
    blocks: Vec<usize>,
    measured: Vec<Item>,
    generation: u64,
    stamp: Option<String>,
    heard: Instant,
    reloading: bool,
    reload_cost: Duration,
    scales: (f32, f32),
    smooth: Smooth,
    attachments: Vec<Attachment>,
    numbered: usize,
    rail_hover: bool,
    drawn: Cell<Option<Option<usize>>>,
    open: HashSet<usize>,
    picks: HashMap<(String, String), Vec<String>>,
    notes: HashMap<(String, String), Entity<InputState>>,
    back: bool,
    opened: Option<Instant>,
    born: HashMap<usize, Instant>,
    autoscroll: Option<Autoscroll>,
    pick: usize,
    dismissed: Option<String>,
    slash_scroll: ScrollHandle,
    queued: Option<String>,
    _subscription: Subscription,
    _intercept: Subscription,
}

impl EventEmitter<ChatEvent> for Chat {}

impl Chat {
    pub fn new(
        remote: Remote,
        entry: SessionEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| menu::field("Ask anything...", window, cx));
        let subscription =
            cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
                InputEvent::Change => {
                    this.pick = 0;
                    cx.notify();
                }
                _ => cx.notify(),
            });
        let chat = cx.entity().downgrade();
        let intercept = cx.intercept_keystrokes(move |event, window, cx| {
            let _ = chat.update(cx, |this, cx| this.intercept(event, window, cx));
        });

        let me = cx.global::<Profile>().me.clone();
        let opened = spawn(cx, open(remote.clone(), entry.clone(), me));

        cx.spawn(async move |this, cx| {
            let frames = match opened.await {
                Ok(Ok((room, frames))) => {
                    let _ = this.update(cx, |this, cx| {
                        this.room = Some(room);
                        this.opened = Some(Instant::now());
                        if let Some(text) = this.queued.take() {
                            this.post(text, cx);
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
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };

            Self::follow(this, frames, 0, cx).await;
        })
        .detach();
        Self::watch(cx);

        Self {
            remote,
            entry,
            room: None,
            failed: None,
            transcript: Transcript::default(),
            input,
            list: {
                let list = ListState::new(0, ListAlignment::Top, px(1000.));
                list.set_follow_mode(FollowMode::Tail);
                list
            },
            blocks: Vec::new(),
            measured: Vec::new(),
            generation: 0,
            stamp: None,
            heard: Instant::now(),
            reloading: false,
            reload_cost: Duration::ZERO,
            scales: (1., 1.),
            smooth: Smooth::default(),
            attachments: Vec::new(),
            numbered: 0,
            rail_hover: false,
            drawn: Cell::new(None),
            open: HashSet::new(),
            picks: HashMap::new(),
            notes: HashMap::new(),
            back: false,
            opened: None,
            born: HashMap::new(),
            autoscroll: None,
            pick: 0,
            dismissed: None,
            slash_scroll: ScrollHandle::new(),
            queued: None,
            _subscription: subscription,
            _intercept: intercept,
        }
    }

    async fn follow(
        this: WeakEntity<Self>,
        mut frames: Frames,
        generation: u64,
        cx: &mut AsyncApp,
    ) {
        while let Some(frame) = frames.next().await {
            let current = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return false;
                }
                this.heard = Instant::now();
                let ours = this.transcript.running;
                let configured = matches!(
                    &frame,
                    Down::Envelope(envelope) if matches!(
                        envelope.event,
                        Event::AgentUpdate {
                            update: SessionUpdate::ConfigOptionUpdate(_),
                            ..
                        }
                    )
                );
                this.transcript.apply(frame);
                if configured {
                    Settings::remember(&this.entry.harness, &this.transcript.options, cx);
                }
                if ours || this.transcript.running {
                    this.stamp = None;
                }
                this.relist();
                cx.notify();

                true
            });
            if !matches!(current, Ok(true)) {
                break;
            }
        }
    }

    // a harness CLI in a terminal writes the same session, and only reloading the transcript shows its turns
    fn watch(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FOLLOW).await;
                let asked = match this.update(cx, |this, cx| this.ask_stamp(cx)) {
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
            && !self.reloading
            && !self.transcript.running
            && self.heard.elapsed() >= FOLLOW.max(self.reload_cost * 2)
    }

    fn ask_stamp(&self, cx: &Context<Self>) -> Option<oneshot::Receiver<anyhow::Result<String>>> {
        self.idle().then(|| {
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
        let opened = spawn(cx, async move {
            remote.close(&entry).await?;
            open(remote, entry, me).await
        });

        cx.spawn(async move |this, cx| {
            let (room, mut frames) = match opened.await {
                Ok(Ok(opened)) => opened,
                result => {
                    if let Ok(Err(error)) = result {
                        log::warn!("cannot reload session: {error:#}");
                    }
                    let _ = this.update(cx, |this, cx| {
                        this.reloading = false;
                        this.failed =
                            Some("Cannot reload this session. Reopen it to try again.".into());
                        cx.notify();
                    });
                    return;
                }
            };

            let mut staged = Transcript::default();
            loop {
                let wait = if staged.items.is_empty() {
                    RELOAD_LIMIT
                } else {
                    SETTLE
                };
                match select(frames.next(), cx.background_executor().timer(wait)).await {
                    Either::Left((Some(frame), _)) => staged.apply(frame),
                    Either::Left((None, _)) | Either::Right(_) => break,
                }
            }

            let swapped = this.update(cx, |this, cx| {
                this.room = Some(room);
                this.transcript = staged;
                this.relist();
                this.reloading = false;
                this.reload_cost = started.elapsed();
                this.heard = Instant::now();
                cx.notify();
            });
            if swapped.is_ok() {
                Self::follow(this, frames, generation, cx).await;
            }
        })
        .detach();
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

    pub fn sync(&mut self, sessions: &[SessionEntry]) {
        if let Some(entry) = sessions
            .iter()
            .find(|entry| entry.harness == self.entry.harness && entry.id == self.entry.id)
        {
            self.entry.title.clone_from(&entry.title);
        }
    }

    pub fn set_back(&mut self, back: bool, cx: &mut Context<Self>) {
        if self.back != back {
            self.back = back;
            cx.notify();
        }
    }

    fn me(&self, cx: &Context<Self>) -> String {
        self.transcript
            .me
            .clone()
            .unwrap_or_else(|| cx.global::<Profile>().me.clone())
    }

    pub fn queue(&mut self, text: String, cx: &mut Context<Self>) {
        if self.room.is_some() {
            self.post(text, cx);
        } else {
            self.queued = Some(text);
        }
    }

    fn agent(&self) -> String {
        self.transcript
            .agents
            .first()
            .cloned()
            .unwrap_or_else(|| self.entry.harness.clone())
    }

    fn configure(&mut self, option: String, value: String, cx: &mut Context<Self>) {
        let Some(room) = &self.room else {
            return;
        };

        options::choose(&mut self.transcript.options, &option, &value);
        room.send(Event::Configure {
            by: self.me(cx),
            agent: self.agent(),
            option: SessionConfigId::new(option),
            value: SessionConfigOptionValue::from(value.as_str()),
        });
        Settings::remember(&self.entry.harness, &self.transcript.options, cx);
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_owned();
        if self.post(text, cx) {
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    fn post(&mut self, text: String, cx: &mut Context<Self>) -> bool {
        let Some(room) = &self.room else {
            return false;
        };
        if (text.is_empty() && self.attachments.is_empty()) || self.transcript.running {
            return false;
        }

        let agent = self.agent();
        let content = std::iter::once(format!("@{agent} {text}").into())
            .chain(
                self.attachments
                    .drain(..)
                    .map(|attachment| attachment.block),
            )
            .collect();
        self.numbered = 0;
        room.send(Event::Message {
            from: Participant::Human(self.me(cx)),
            content,
        });
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();

        true
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(room) = &self.room {
            room.send(Event::Cancel { by: self.me(cx) });
        }
    }

    fn answer(&mut self, id: String, option: String, cx: &mut Context<Self>) {
        if let Some(room) = &self.room {
            room.send(Event::PermissionAnswer {
                id,
                by: self.me(cx),
                outcome: RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(option)),
            });
        }
    }

    fn pick(&mut self, slot: (String, String), value: String, multi: bool, cx: &mut Context<Self>) {
        let picked = self.picks.entry(slot).or_default();
        if !multi {
            picked.clear();
            picked.push(value);
        } else if let Some(at) = picked.iter().position(|item| *item == value) {
            picked.remove(at);
        } else {
            picked.push(value);
        }
        cx.notify();
    }

    fn reply(&mut self, id: &str, fields: &[Field], accept: bool, cx: &mut Context<Self>) {
        let Some(room) = &self.room else {
            return;
        };

        let action = if accept {
            let mut content = BTreeMap::new();
            for field in fields {
                let slot = (id.to_owned(), field.key.clone());
                let value = if field.choices.is_empty() {
                    let text = self
                        .notes
                        .get(&slot)
                        .map(|note| note.read(cx).value().trim().to_owned())
                        .unwrap_or_default();
                    (!text.is_empty()).then_some(ElicitationContentValue::String(text))
                } else {
                    let picked = self.picks.get(&slot).cloned().unwrap_or_default();
                    match (field.multi, picked.first()) {
                        (true, Some(_)) => Some(ElicitationContentValue::StringArray(picked)),
                        (false, Some(first)) => {
                            Some(ElicitationContentValue::String(first.clone()))
                        }
                        (_, None) => None,
                    }
                };
                if let Some(value) = value {
                    content.insert(field.key.clone(), value);
                }
            }
            ElicitationAction::Accept(ElicitationAcceptAction::new().content(content))
        } else {
            ElicitationAction::Decline
        };

        room.send(Event::QuestionAnswer {
            id: id.to_owned(),
            by: self.me(cx),
            response: CreateElicitationResponse::new(action),
        });
    }

    fn ensure_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for item in &self.transcript.items {
            let Item::Question { id, fields, .. } = item else {
                continue;
            };
            for field in fields.iter().filter(|field| field.choices.is_empty()) {
                let placeholder = field.title.clone().unwrap_or_default();
                self.notes
                    .entry((id.clone(), field.key.clone()))
                    .or_insert_with(|| {
                        cx.new(|cx| menu::field("", window, cx).placeholder(placeholder))
                    });
            }
        }
    }

    fn pending(&self) -> Option<usize> {
        self.transcript.items.iter().rposition(|item| {
            matches!(
                item,
                Item::Permission {
                    answered: false,
                    ..
                } | Item::Question {
                    answered: false,
                    ..
                }
            )
        })
    }

    fn render_ask(
        &self,
        index: usize,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match self.transcript.items.get(index)? {
            Item::Permission {
                id,
                title,
                options,
                answered,
            } => {
                Some(
                    v_flex()
                        .gap_3()
                        .p_4()
                        .rounded_xl()
                        .border_1()
                        .border_color(palette.border)
                        .bg(palette.raised)
                        .child(div().font_semibold().child("Permission requested"))
                        .child(
                            div()
                                .text_sm()
                                .text_color(palette.muted)
                                .child(SharedString::from(title.clone())),
                        )
                        .child(h_flex().gap_2().flex_wrap().children(
                            options.iter().enumerate().map(|(n, option)| {
                                let id = id.clone();
                                let picked = option.option_id.0.to_string();
                                Button::new(("permission", index * 16 + n))
                                    .small()
                                    .when(n == 0, |button| button.primary())
                                    .when(n > 0, |button| button.outline())
                                    .label(SharedString::from(option.name.clone()))
                                    .disabled(*answered)
                                    .when(!*answered, |button| button.cursor_pointer())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.answer(id.clone(), picked.clone(), cx)
                                    }))
                            }),
                        ))
                        .into_any_element(),
                )
            }
            Item::Question {
                id,
                message,
                fields,
                answered,
            } => Some(self.render_question(id, message, fields, *answered, palette, cx)),
            _ => None,
        }
    }

    fn render_question(
        &self,
        id: &str,
        message: &str,
        fields: &[Field],
        answered: bool,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut card = v_flex()
            .gap_4()
            .p_4()
            .rounded_xl()
            .border_1()
            .border_color(palette.border)
            .bg(palette.raised)
            .child(
                h_flex()
                    .gap_2()
                    .font_semibold()
                    .child(Icon::new(IconName::CircleQuestionMark).size_4())
                    .child(SharedString::from(message.to_owned())),
            );

        if answered {
            return card
                .child(div().text_sm().text_color(palette.muted).child("Answered"))
                .into_any_element();
        }

        for field in fields {
            let slot = (id.to_owned(), field.key.clone());

            if field.choices.is_empty() {
                if let Some(note) = self.notes.get(&slot) {
                    card = card.child(menu::editable(note).child(Input::new(note).small()));
                }
                continue;
            }

            let heading = v_flex()
                .gap_0p5()
                .children(field.title.clone().map(|title| {
                    div()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(SharedString::from(title))
                }))
                .children(
                    field
                        .description
                        .clone()
                        .map(|text| div().child(SharedString::from(text))),
                );

            let picked = self.picks.get(&slot);
            let rows = field.choices.iter().enumerate().map(|(n, choice)| {
                let on = picked.is_some_and(|picked| picked.contains(&choice.value));
                let icon = match (field.multi, on) {
                    (true, true) => IconName::SquareCheck,
                    (true, false) => IconName::Square,
                    (false, true) => IconName::CircleDot,
                    (false, false) => IconName::Circle,
                };
                let slot = slot.clone();
                let value = choice.value.clone();
                let multi = field.multi;

                h_flex()
                    .id(SharedString::from(format!("{id}/{}/{n}", field.key)))
                    .gap_3()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(palette.border)
                    .when(on, |row| row.bg(palette.selected))
                    .hover(|row| row.bg(palette.hover))
                    .child(Icon::new(icon).size_4().flex_none())
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(SharedString::from(choice.title.clone()))
                            .children(choice.description.clone().map(|text| {
                                div()
                                    .text_sm()
                                    .text_color(palette.muted)
                                    .child(SharedString::from(text))
                            })),
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pick(slot.clone(), value.clone(), multi, cx)
                    }))
            });

            card = card.child(v_flex().gap_2().child(heading).children(rows));
        }

        let submit_fields = fields.to_vec();
        let submit_id = id.to_owned();
        let skip_id = id.to_owned();

        card.child(
            h_flex()
                .gap_2()
                .child(
                    Button::new(SharedString::from(format!("{id}/submit")))
                        .small()
                        .primary()
                        .label("Submit")
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.reply(&submit_id, &submit_fields, true, cx)
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("{id}/skip")))
                        .small()
                        .ghost()
                        .label("Skip")
                        .cursor_pointer()
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.reply(&skip_id, &[], false, cx)),
                        ),
                ),
        )
        .into_any_element()
    }

    fn toggle(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.open.remove(&index) {
            self.open.insert(index);
        }
        self.relist();
        let block = self.blocks.partition_point(|&start| start <= index);
        if block > 0 {
            self.list.remeasure_items(block - 1..block);
        }
        cx.notify();
    }

    fn disclosure(
        &self,
        index: usize,
        icon: Option<IconName>,
        label: String,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let open = self.open.contains(&index);

        h_flex()
            .id(("disclosure", index))
            .gap_2()
            .text_color(palette.muted)
            .hover(|row| row.text_color(palette.text))
            .children(icon.map(|icon| Icon::new(icon).size_4()))
            .child(label)
            .child(motion::chevron(("chevron", index), open))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(index, cx)))
    }

    fn render_block(&self, start: usize, palette: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let items = &self.transcript.items;
        let mut out = Vec::new();
        let mut index = start;

        if index < items.len() {
            match &items[index] {
                Item::User(text) => {
                    let (body, names) = tidy(text);
                    let chips: Vec<_> = names
                        .into_iter()
                        .map(|name| {
                            h_flex()
                                .gap_1()
                                .px_2()
                                .py_0p5()
                                .rounded_md()
                                .bg(palette.raised)
                                .text_xs()
                                .text_color(palette.muted)
                                .child(Icon::new(IconName::Paperclip).size_3())
                                .child(SharedString::from(name))
                        })
                        .collect();
                    out.push(
                        h_flex()
                            .justify_end()
                            .child(
                                v_flex()
                                    .id(("user", index))
                                    .context_menu(menu::copy_message(body.clone()))
                                    .max_w(relative(0.8))
                                    .items_end()
                                    .gap_2()
                                    .px_4()
                                    .py_3()
                                    .rounded_2xl()
                                    .bg(palette.bubble)
                                    .when(!body.is_empty(), |bubble| {
                                        bubble.child(
                                            div().w_full().child(SharedString::from(body.clone())),
                                        )
                                    })
                                    .when(!chips.is_empty(), |bubble| {
                                        bubble.child(h_flex().flex_wrap().gap_1p5().children(chips))
                                    }),
                            )
                            .into_any_element(),
                    );
                }
                Item::Agent { text, .. } => out.push(
                    div()
                        .id(("agent-menu", index))
                        .context_menu(menu::copy_message(text.clone()))
                        .w_full()
                        .min_w_0()
                        .child(
                            TextView::markdown(("agent", index), text.clone())
                                .w_full()
                                .line_height(relative(1.6))
                                .selectable(true)
                                .scrollable(false),
                        )
                        .into_any_element(),
                ),
                Item::Thought(text) => {
                    let open = self.open.contains(&index);
                    out.push(
                        v_flex()
                            .gap_2()
                            .child(self.disclosure(
                                index,
                                Some(IconName::Brain),
                                "Thought".into(),
                                palette,
                                cx,
                            ))
                            .when(open, |column| {
                                column.child(motion::rise(
                                    div()
                                        .pl_6()
                                        .text_size(rems(0.8125 * self.scales.1))
                                        .text_color(palette.muted)
                                        .child(SharedString::from(text.trim().to_owned())),
                                    ("thought", index),
                                ))
                            })
                            .into_any_element(),
                    );
                }
                Item::Tool { .. } => {
                    let start = index;
                    while index + 1 < items.len() && matches!(items[index + 1], Item::Tool { .. }) {
                        index += 1;
                    }
                    let tools = &items[start..=index];
                    let open = self.open.contains(&start);
                    let label = if tools.len() == 1 {
                        "Used 1 tool".to_owned()
                    } else {
                        format!("Used {} tools", tools.len())
                    };
                    let rows = tools.iter().filter_map(|tool| match tool {
                        Item::Tool { title, status, .. } => Some(
                            h_flex()
                                .gap_2()
                                .pl_2()
                                .text_size(rems(0.8125 * self.scales.1))
                                .text_color(palette.muted)
                                .child(Icon::new(IconName::Wrench).size_3p5())
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child(SharedString::from(title.clone())),
                                )
                                .child(status_mark(*status, palette)),
                        ),
                        _ => None,
                    });
                    out.push(
                        v_flex()
                            .gap_2()
                            .child(self.disclosure(start, None, label, palette, cx))
                            .when(open, |column| {
                                column.child(motion::rise(
                                    v_flex().gap_2().children(rows),
                                    ("tools", start),
                                ))
                            })
                            .into_any_element(),
                    );
                }
                Item::Permission { .. } | Item::Question { .. }
                    if self.pending() == Some(index) =>
                {
                    out.push(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .text_color(palette.muted)
                            .child(Icon::new(IconName::CircleQuestionMark).size_4())
                            .child("Waiting for your answer")
                            .into_any_element(),
                    );
                }
                Item::Permission { .. } | Item::Question { .. } => {
                    out.push(
                        self.render_ask(index, palette, cx)
                            .unwrap_or_else(|| div().into_any_element()),
                    );
                }
            }
        }

        out.pop().unwrap_or_else(|| div().into_any_element())
    }
}

fn status_mark(status: ToolCallStatus, palette: &Palette) -> AnyElement {
    let (label, color) = match status {
        ToolCallStatus::Pending => ("Pending", palette.muted),
        ToolCallStatus::InProgress => {
            return h_flex()
                .flex_none()
                .gap_1p5()
                .child(Spinner::new().xsmall().color(palette.muted))
                .child("Running")
                .into_any_element();
        }
        ToolCallStatus::Completed => ("Done", palette.live),
        ToolCallStatus::Failed => ("Failed", palette.danger),
        _ => ("", palette.muted),
    };

    div()
        .flex_none()
        .text_color(color)
        .child(label)
        .into_any_element()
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
        if let Some(step) = self.smooth.step(window) {
            self.list.scroll_by(step);
        }
        let palette = Palette::of(cx);
        let running = self.transcript.running;
        let ready = self.room.is_some();
        let folder = self.entry.folder();
        let loading = self.failed.is_none()
            && self.transcript.items.is_empty()
            && self.entry.updated_at.is_some();
        let focused = self.input.focus_handle(cx).is_focused(window);

        let status = if let Some(failed) = &self.failed {
            Some(
                div()
                    .text_color(palette.danger)
                    .child(failed.clone())
                    .into_any_element(),
            )
        } else if !ready {
            Some(ShimmerText::new("Opening session").into_any_element())
        } else if running {
            Some(ShimmerText::new("Working").into_any_element())
        } else {
            None
        };

        let title = h_flex()
            .gap_2()
            .min_w_0()
            .when(self.back, |row| {
                row.child(
                    Button::new("back")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::ArrowLeft))
                        .cursor_pointer()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatEvent::Back))),
                )
            })
            .child(badge(&folder, &self.entry.harness))
            .when(!self.back, |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_color(palette.muted)
                        .child(SharedString::from(folder.clone())),
                )
                .child(div().flex_none().text_color(palette.muted).child("/"))
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_semibold()
                    .child(SharedString::from(self.entry.label())),
            );

        let back = self.back;
        let column = move || {
            div()
                .w_full()
                .max_w(rems(48.))
                .mx_auto()
                .when(back, |column| column.px_3())
                .when(!back, |column| column.px_6())
        };
        self.drawn.set(None);
        let rail = self.render_rail(&palette, cx);
        let ask = self
            .pending()
            .and_then(|index| Some((index, self.render_ask(index, &palette, cx)?)));
        let asking = ask.is_some();
        let commands = self.render_commands(&palette, cx);
        if let Some(drawn) = self.drawn.get() {
            cx.on_next_frame(window, move |this, _, cx| {
                if this.current_marker(&this.markers()) != drawn {
                    cx.notify();
                }
            });
        }

        let overlay = match self.autoscroll.as_mut() {
            Some(state) => {
                let current = -self.list.scroll_px_offset_for_scrollbar().y;
                let max = self.list.max_offset_for_scrollbar().y;
                let delta = state
                    .step(window.mouse_position())
                    .clamp(-current, (max - current).max(px(0.)));
                self.list.scroll_by(delta);
                window.request_animation_frame();
                Some(state.render(
                    cx.entity().downgrade(),
                    |this| &mut this.autoscroll,
                    &palette,
                ))
            }
            None => None,
        };

        let transcript = if loading {
            motion::fade(
                v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .text_color(palette.muted)
                    .child(Spinner::new().color(palette.muted))
                    .child("Loading conversation"),
                "loading",
            )
            .into_any_element()
        } else {
            motion::fade(
                div()
                    .size_full()
                    .relative()
                    .text_size(rems(0.875 * scales.1))
                    .child(
                        list(
                            self.list.clone(),
                            cx.processor(|this, ix: usize, window, cx| {
                                this.render_row(ix, window, cx)
                            }),
                        )
                        .size_full(),
                    )
                    .child(self.smooth.catcher()),
                "transcript-in",
            )
            .into_any_element()
        };

        let attachments = self.attachments.iter().enumerate().map(|(n, attachment)| {
            motion::rise(
                h_flex()
                    .gap_1p5()
                    .pl_2()
                    .pr_1()
                    .py_0p5()
                    .rounded_md()
                    .bg(palette.bubble)
                    .text_sm()
                    .child(
                        Icon::new(IconName::Paperclip)
                            .size_3p5()
                            .text_color(palette.muted),
                    )
                    .child(
                        div()
                            .text_color(palette.muted)
                            .child(SharedString::from(format!("#{}", attachment.id))),
                    )
                    .child(
                        div()
                            .max_w(rems(14.))
                            .truncate()
                            .child(SharedString::from(attachment.name.clone())),
                    )
                    .child(
                        Button::new(("detach", n))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::X))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if n < this.attachments.len() {
                                    let removed = this.attachments.remove(n);
                                    this.untag(&removed.tag, window, cx);
                                }
                                cx.notify();
                            })),
                    ),
                SharedString::from(format!("chip/{}", attachment.id)),
            )
        });

        let pick: options::Pick = {
            let chat = cx.entity().downgrade();
            std::rc::Rc::new(move |option, value, _, cx| {
                let _ = chat.update(cx, |this, cx| this.configure(option, value, cx));
            })
        };

        let action = if running {
            Button::new("cancel")
                .primary()
                .small()
                .icon(Icon::new(IconName::Square))
                .rounded_full()
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
        } else {
            Button::new("send")
                .primary()
                .small()
                .icon(Icon::new(IconName::ArrowUp))
                .rounded_full()
                .disabled(!ready)
                .when(ready, |button| button.cursor_pointer())
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
        };

        v_flex()
            .size_full()
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.attach(files(paths), window, cx);
            }))
            .children(overlay)
            .child(header(title.flex_1()))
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
                    .child(transcript)
                    .children(rail)
                    .vertical_scrollbar(&self.list),
            )
            .child(
                column()
                    .flex_none()
                    .pb_3()
                    .relative()
                    .children(commands)
                    .when_some(ask, |column, (index, ask)| {
                        column.child(motion::rise(
                            div()
                                .id("ask")
                                .max_h(rems(26.))
                                .overflow_y_scroll()
                                .rounded_xl()
                                .shadow_md()
                                .child(ask),
                            ("ask", index),
                        ))
                    })
                    .when(!asking, |column| {
                        column.child(
                            v_flex()
                                .gap_3()
                                .p_3()
                                .rounded_2xl()
                                .border_1()
                                .border_color(palette.border)
                                .bg(palette.raised)
                                .shadow_md()
                                .with_spring("composer-focus", motion::spring(focused), {
                                    let border = palette.border;
                                    let ring = palette.muted;
                                    move |composer, phase| {
                                        composer.border_color(
                                            border.blend(ring.opacity(0.6 * phase.0.clamp(0., 1.))),
                                        )
                                    }
                                })
                                .map_element(|composer| {
                                    composer
                                        .when(!self.attachments.is_empty(), |composer| {
                                            composer.child(
                                                h_flex().flex_wrap().gap_2().children(attachments),
                                            )
                                        })
                                        .child(
                                            menu::editable(&self.input).child(
                                                Input::new(&self.input)
                                                    .appearance(false)
                                                    .px_0()
                                                    .on_paste({
                                                        let chat = cx.entity().downgrade();
                                                        move |clipboard, window, cx| {
                                                            chat.update(cx, |this, cx| {
                                                                this.paste(clipboard, window, cx)
                                                            })
                                                            .unwrap_or(false)
                                                        }
                                                    }),
                                            ),
                                        )
                                        .child(
                                            h_flex()
                                                .justify_between()
                                                .items_center()
                                                .child(
                                                    h_flex()
                                                        .gap_2()
                                                        .text_sm()
                                                        .text_color(palette.muted)
                                                        .child(
                                                            Button::new("attach")
                                                                .ghost()
                                                                .small()
                                                                .icon(Icon::new(
                                                                    IconName::Paperclip,
                                                                ))
                                                                .tooltip("Attach files")
                                                                .cursor_pointer()
                                                                .on_click(cx.listener(
                                                                    |this, _, window, cx| {
                                                                        this.browse(window, cx)
                                                                    },
                                                                )),
                                                        )
                                                        .child(options::render(
                                                            "option",
                                                            &self.transcript.options,
                                                            &pick,
                                                            &palette,
                                                        ))
                                                        .children(status.map(|status| {
                                                            motion::fade(
                                                                div().child(status),
                                                                "status",
                                                            )
                                                        })),
                                                )
                                                .child(motion::fade(
                                                    div().child(action),
                                                    ("action", usize::from(running)),
                                                )),
                                        )
                                }),
                        )
                    }),
            )
    }
}

impl Chat {
    fn suggestions(&self, cx: &gpui_kit::App) -> Vec<SlashCommand> {
        let text = self.input.read(cx).value();
        if self.dismissed.as_deref() == Some(text.as_ref()) {
            return Vec::new();
        }
        let Some(typed) = text.strip_prefix('/') else {
            return Vec::new();
        };
        if typed.contains(char::is_whitespace) {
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

    fn intercept(&mut self, event: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.input.focus_handle(cx).is_focused(window) || event.keystroke.modifiers.modified() {
            return;
        }
        let hits = self.suggestions(cx);
        if hits.is_empty() {
            return;
        }

        let pick = self.pick.min(hits.len() - 1);
        match event.keystroke.key.as_str() {
            "up" => self.pick = (pick + hits.len() - 1) % hits.len(),
            "down" => self.pick = (pick + 1) % hits.len(),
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
            "escape" => self.dismissed = Some(self.input.read(cx).value().to_string()),
            _ => return,
        }
        self.slash_scroll.scroll_to_item(self.pick);
        cx.stop_propagation();
        cx.notify();
    }

    fn complete(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.pick = 0;
        self.input.update(cx, |input, cx| {
            input.set_value(format!("/{name} "), window, cx);
            input.focus(window, cx);
        });
    }

    fn render_commands(&self, palette: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let hits = self.suggestions(cx);
        if hits.is_empty() {
            return None;
        }
        let pick = self.pick.min(hits.len() - 1);

        Some(
            v_flex()
                .id("slash-commands")
                .absolute()
                .bottom_full()
                .left_0()
                .right_0()
                .mx(if self.back { rems(0.75) } else { rems(1.5) })
                .max_h(rems(18.))
                .overflow_y_scroll()
                .track_scroll(&self.slash_scroll)
                .p_1()
                .rounded_xl()
                .border_1()
                .border_color(palette.border)
                .bg(palette.raised)
                .shadow_lg()
                .children(hits.into_iter().enumerate().map(|(n, command)| {
                    let name = command.name.clone();
                    h_flex()
                        .id(("slash", n))
                        .gap_3()
                        .px_2p5()
                        .py_1p5()
                        .rounded_lg()
                        .text_sm()
                        .when(n == pick, |row| row.bg(palette.hover))
                        .hover(|row| row.bg(palette.hover))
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
                        }))
                }))
                .into_any_element(),
        )
    }

    fn relist(&mut self) {
        let items = &self.transcript.items;
        let mut blocks = Vec::new();
        let mut start = 0;

        while start < items.len() {
            let mut end = start;
            if matches!(items[start], Item::Tool { .. }) {
                while end + 1 < items.len() && matches!(items[end + 1], Item::Tool { .. }) {
                    end += 1;
                }
            }
            blocks.push(start);
            start = end + 1;
        }

        let old = self.blocks.len();
        let kept = old.min(blocks.len());
        self.list.splice(kept..old, blocks.len() - kept);
        for ix in 0..kept {
            let end = blocks.get(ix + 1).copied().unwrap_or(items.len());
            let changed = self.blocks[ix] != blocks[ix]
                || self
                    .blocks
                    .get(ix + 1)
                    .copied()
                    .unwrap_or(self.measured.len())
                    != end
                || (blocks[ix]..end).any(|i| self.measured.get(i) != items.get(i));
            if changed {
                self.list.remeasure_items(ix..ix + 1);
            }
        }
        self.measured.clone_from(items);
        if self.opened.is_some_and(|opened| opened.elapsed() > HISTORY) {
            let now = Instant::now();
            self.born.extend((old..blocks.len()).map(|ix| (ix, now)));
        }
        self.born.retain(|_, at| at.elapsed() < motion::ENTER);
        self.blocks = blocks;
    }

    fn render_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(&start) = self.blocks.get(ix) else {
            return div().into_any_element();
        };
        let palette = Palette::of(cx);

        let row = div()
            .w_full()
            .max_w(rems(48.))
            .mx_auto()
            .px_6()
            .pb_5()
            .when(self.back, |row| row.pl_4().pr_8())
            .when(ix == 0, |row| row.pt_4())
            .child(self.render_block(start, &palette, cx));
        let row = h_flex().w_full().justify_center().child(row);

        match motion::young(self.born.get(&ix).copied()) {
            Some(delta) => motion::settle(row, delta, window, cx).into_any_element(),
            None => row.into_any_element(),
        }
    }

    fn markers(&self) -> Vec<(usize, String)> {
        self.blocks
            .iter()
            .enumerate()
            .filter_map(|(ix, start)| match self.transcript.items.get(*start) {
                Some(Item::User(text)) => {
                    let (body, names) = tidy(text);
                    let label = body
                        .lines()
                        .find(|line| !line.trim().is_empty())
                        .map(|line| line.trim().to_owned())
                        .or_else(|| names.into_iter().next())
                        .unwrap_or_default();
                    Some((ix, label))
                }
                _ => None,
            })
            .collect()
    }

    fn current_marker(&self, markers: &[(usize, String)]) -> Option<usize> {
        if self.list.is_following_tail() {
            return markers.len().checked_sub(1);
        }
        let top = self.list.logical_scroll_top().item_ix;

        markers
            .iter()
            .rposition(|(ix, _)| *ix <= top)
            .or((!markers.is_empty()).then_some(0))
    }

    fn jump(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.list.scroll_to(ListOffset {
            item_ix: ix,
            offset_in_item: px(0.),
        });
        cx.notify();
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let markers = self.markers();
        let top = self.list.logical_scroll_top();
        let target = if forward {
            markers.iter().find(|(ix, _)| *ix > top.item_ix)
        } else {
            markers.iter().rev().find(|(ix, _)| {
                *ix < top.item_ix || (*ix == top.item_ix && top.offset_in_item > px(1.))
            })
        };

        match target {
            Some((ix, _)) => self.jump(*ix, cx),
            None if forward => {
                self.list.set_follow_mode(FollowMode::Tail);
                cx.notify();
            }
            None => self.jump(0, cx),
        }
    }

    fn render_rail(&self, palette: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let markers = self.markers();
        if markers.len() < 2 {
            return None;
        }
        let current = self.current_marker(&markers);
        self.drawn.set(Some(current));
        let labels = self.rail_hover;

        let anchor = current.unwrap_or(markers.len() - 1);
        let rows = markers.iter().enumerate().map(|(n, (ix, label))| {
            let on = current == Some(n);
            let ix = *ix;
            let delay = (n.abs_diff(anchor) as f32 * LABEL_STAGGER).min(LABEL_STAGGER_MAX);

            h_flex()
                .id(("marker", n))
                .justify_end()
                .items_center()
                .gap_2()
                .h_6()
                .px_1()
                .rounded_md()
                .text_sm()
                .text_color(if on { palette.text } else { palette.muted })
                .hover(|row| row.bg(palette.hover).text_color(palette.text))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .overflow_hidden()
                        .child(
                            div()
                                .flex_none()
                                .w(rems(LABEL_WIDTH))
                                .truncate()
                                .child(SharedString::from(format!("{}. {label}", n + 1))),
                        )
                        .with_spring(
                            ("marker-label", n),
                            motion::spring(labels),
                            move |cell, phase| {
                                let shown = ((phase.0 - delay) / (1. - delay)).clamp(0., 1.);
                                cell.w(rems(LABEL_WIDTH * shown)).opacity(shown)
                            },
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .h_0p5()
                        .rounded_full()
                        .bg(if on { palette.text } else { palette.muted })
                        .with_spring(("dash", n), motion::spring(on), |dash, phase| {
                            dash.w(rems(0.625 + 0.375 * phase.0))
                        }),
                )
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.jump(ix, cx)))
        });

        Some(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .when(self.back, |rail| rail.right_1())
                .when(!self.back, |rail| rail.right_4())
                .flex()
                .items_center()
                .child(
                    v_flex()
                        .id("rail")
                        .items_end()
                        .gap_1()
                        .p_1()
                        .rounded_xl()
                        .border_1()
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            this.rail_hover = *hovered;
                            cx.notify();
                        }))
                        .with_spring("rail-surface", motion::spring(labels), {
                            let surface = palette.raised;
                            let border = palette.border;
                            move |rail, phase| {
                                let shown = phase.0.clamp(0., 1.);
                                rail.bg(surface.opacity(shown))
                                    .border_color(border.opacity(shown))
                                    .when(shown > 0.5, |rail| rail.shadow_lg())
                            }
                        })
                        .child(
                            v_flex()
                                .id("markers")
                                .max_h(rems(20.))
                                .overflow_y_scroll()
                                .children(rows),
                        )
                        .child(
                            h_flex()
                                .gap_0p5()
                                .when(!labels, |buttons| buttons.invisible())
                                .child(
                                    Button::new("previous-prompt")
                                        .ghost()
                                        .xsmall()
                                        .icon(Icon::new(IconName::ArrowUp))
                                        .cursor_pointer()
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.step(false, cx)),
                                        ),
                                )
                                .child(
                                    Button::new("next-prompt")
                                        .ghost()
                                        .xsmall()
                                        .icon(Icon::new(IconName::ArrowDown))
                                        .cursor_pointer()
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.step(true, cx)),
                                        ),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });

        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.attach(paths.into_iter().map(Source::File).collect(), window, cx)
                });
            }
        })
        .detach();
    }

    fn paste(
        &mut self,
        clipboard: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut text = "";
        let mut image = None;
        let mut paths = Vec::new();
        for entry in clipboard.entries() {
            match entry {
                ClipboardEntry::String(string) => text = string.text().trim(),
                ClipboardEntry::Image(found) => image = Some(found),
                ClipboardEntry::ExternalPaths(found) => paths = files(found),
            }
        }

        // screenshot tools put the saved file's path beside the pixels; apps like Excel put real text
        let sources = match image {
            Some(image) if text.is_empty() || Path::new(text).is_absolute() => {
                vec![Source::Image(image.clone())]
            }
            _ if !paths.is_empty() => paths,
            _ => return false,
        };

        let tags = self.attach(sources, window, cx).join(" ");
        self.input
            .update(cx, |input, cx| input.replace(tags, window, cx));
        true
    }

    fn attach(
        &mut self,
        sources: Vec<Source>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<String> {
        let pending = sources
            .into_iter()
            .map(|source| {
                self.numbered += 1;
                let tag = format!("[#{} {}]", self.numbered, source.kind());
                (self.numbered, tag, source)
            })
            .collect::<Vec<_>>();
        let tags = pending.iter().map(|(_, tag, _)| tag.clone()).collect();

        let loaded = cx.background_spawn(async move {
            pending
                .into_iter()
                .map(|(id, tag, source)| {
                    let loaded = source.load();
                    if let Err(error) = &loaded {
                        log::warn!("cannot attach: {error:#}");
                    }
                    (id, tag, loaded)
                })
                .collect::<Vec<_>>()
        });

        cx.spawn_in(window, async move |this, cx| {
            let loaded = loaded.await;
            let _ = this.update_in(cx, |this, window, cx| {
                for (id, tag, loaded) in loaded {
                    match loaded {
                        Ok((name, block)) => this.attachments.push(Attachment {
                            id,
                            tag,
                            name,
                            block,
                        }),
                        Err(_) => this.untag(&tag, window, cx),
                    }
                }
                cx.notify();
            });
        })
        .detach();

        tags
    }

    fn untag(&mut self, tag: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        if text.contains(tag) {
            let text = text.replace(tag, "");
            self.input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
    }
}

struct Attachment {
    id: usize,
    tag: String,
    name: String,
    block: ContentBlock,
}

enum Source {
    File(PathBuf),
    Image(Image),
}

impl Source {
    fn kind(&self) -> &'static str {
        match self {
            Source::File(path) if image_mime(path).is_none() => "file",
            _ => "image",
        }
    }

    fn load(self) -> anyhow::Result<(String, ContentBlock)> {
        match self {
            Source::File(path) => file(&path).with_context(|| path.display().to_string()),
            Source::Image(clip) => pasted(clip),
        }
    }
}

fn files(paths: &ExternalPaths) -> Vec<Source> {
    paths.paths().iter().cloned().map(Source::File).collect()
}

fn image_mime(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

fn file(path: &Path) -> anyhow::Result<(String, ContentBlock)> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    anyhow::ensure!(
        std::fs::metadata(path)?.len() <= ATTACHMENT_LIMIT,
        "larger than {ATTACHMENT_LIMIT} bytes"
    );
    let bytes = std::fs::read(path)?;
    let uri = format!(
        "file:///{}",
        path.display()
            .to_string()
            .replace('\\', "/")
            .trim_start_matches('/')
    );

    let block = match image_mime(path) {
        Some(mime) => ContentBlock::Image(ImageContent::new(STANDARD.encode(&bytes), mime)),
        None => match String::from_utf8(bytes) {
            Ok(text) => ContentBlock::Resource(EmbeddedResource::new(
                EmbeddedResourceResource::TextResourceContents(TextResourceContents::new(
                    text, uri,
                )),
            )),
            Err(_) => ContentBlock::ResourceLink(ResourceLink::new(name.clone(), uri)),
        },
    };

    Ok((name, block))
}

fn pasted(clip: Image) -> anyhow::Result<(String, ContentBlock)> {
    let (bytes, format) = match clip.format {
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::Webp => {
            (clip.bytes, clip.format)
        }
        _ => {
            let mut png = Vec::new();
            image::load_from_memory(&clip.bytes)?
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
            (png, ImageFormat::Png)
        }
    };
    let block = ContentBlock::Image(ImageContent::new(
        STANDARD.encode(&bytes),
        format.mime_type(),
    ));

    Ok((format!("image.{}", format.extension()), block))
}

async fn open(
    remote: Remote,
    entry: SessionEntry,
    me: String,
) -> anyhow::Result<(RoomSender, Frames)> {
    let (room, mut down) = remote.open(&entry, &me).await?;
    let (tx, rx) = mpsc::unbounded();
    tokio::spawn(async move {
        while let Some(frame) = down.recv().await {
            if tx.unbounded_send(frame).is_err() {
                break;
            }
        }
    });

    Ok((room, rx))
}
