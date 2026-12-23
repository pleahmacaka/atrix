mod actions;
mod sync;

use std::collections::{HashMap, HashSet};

use atrix_client::SessionEntry;
use atrix_client::bot::{self, Change, Channel, EVERYTHING};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::{Icon, Sizable, Size, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, EntityId, SharedString, StyleRefinement, Subscription,
    Window, div, rems,
};

use self::actions::ChannelMenu;
pub(super) use self::sync::known;
use super::sidebar::nav_entry;
use super::{MOBILE, Page, Workspace, line};
use crate::chat::Chat;
use crate::settings::Settings;
use crate::style::Palette;
use crate::touch::Touch;
use crate::{Profile, menu, motion};

struct Naming {
    channel: Option<String>,
    input: Entity<InputState>,
    _subscription: Subscription,
}

struct Attached {
    chat: Entity<Chat>,
    owner: String,
    harness: String,
    session: String,
    _subscription: Subscription,
}

impl Attached {
    fn serves(&self, channel: &Channel) -> bool {
        self.owner == channel.owner
            && self.harness == channel.harness
            && channel
                .session
                .as_ref()
                .is_none_or(|session| *session == self.session)
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Listed {
    list: Vec<Channel>,
    naming: Option<(Option<String>, EntityId)>,
}

pub(super) struct Channels {
    list: Vec<Channel>,
    current: String,
    chats: HashMap<String, Attached>,
    starting: HashSet<String>,
    fresh: HashSet<String>,
    failed: HashMap<String, SharedString>,
    offline: HashSet<String>,
    missed: HashMap<String, usize>,
    unlisted: Option<SharedString>,
    naming: Option<Naming>,
    watching: bool,
    pinging: bool,
}

impl Channels {
    pub(super) fn load(_: &App) -> Self {
        let everything = Channel {
            id: EVERYTHING.to_owned(),
            name: "Everything".to_owned(),
            harness: String::new(),
            owner: String::new(),
            session: None,
            updated: 0,
        };

        Self {
            list: vec![everything],
            current: EVERYTHING.to_owned(),
            chats: HashMap::new(),
            starting: HashSet::new(),
            fresh: HashSet::new(),
            failed: HashMap::new(),
            offline: HashSet::new(),
            missed: HashMap::new(),
            unlisted: None,
            naming: None,
            watching: false,
            pinging: false,
        }
    }

    fn find(&self, id: &str) -> Option<&Channel> {
        self.list.iter().find(|channel| channel.id == id)
    }

    fn find_mut(&mut self, id: &str) -> Option<&mut Channel> {
        self.list.iter_mut().find(|channel| channel.id == id)
    }

    pub(super) fn listed(&self) -> Listed {
        let naming = self.naming.as_ref();

        Listed {
            list: self.list.clone(),
            naming: naming.map(|naming| (naming.channel.clone(), naming.input.entity_id())),
        }
    }

    pub(super) fn chat(&self, id: &str) -> Option<Entity<Chat>> {
        self.chats.get(id).map(|attached| attached.chat.clone())
    }
}

pub(super) fn is_channel(entry: &SessionEntry, cx: &App) -> bool {
    let local = cx
        .global::<Profile>()
        .data_dir
        .as_ref()
        .is_some_and(|dir| bot::channel_of(dir, &entry.cwd).is_some());

    local || known(cx).contains(&entry.id)
}

impl Workspace {
    pub(super) fn chat_enabled(&self, cx: &App) -> bool {
        Settings::get(cx).bot
    }

    pub(super) fn chatting(&self, cx: &App) -> bool {
        self.chatting && self.chat_enabled(cx)
    }

    pub(super) fn switch_mode(&mut self, chat: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.chatting(cx) == chat {
            return;
        }
        self.chatting = chat;

        if MOBILE {
            if chat {
                self.watch_channels(window, cx);
            }
            cx.notify();
            return;
        }
        if chat {
            self.watch_channels(window, cx);
            let id = self.channels.current.clone();
            self.open_channel(id, window, cx);
            return;
        }
        let page = self
            .active
            .and_then(|id| self.pane_chat(id))
            .map_or(Page::Home, Page::Chat);
        self.show(page, cx);
    }

    fn open_channel(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.channels.current.clone_from(&id);
        self.ensure_channel(&id, window, cx);
        self.show(Page::Channel(id), cx);
    }

    fn start_naming(
        &mut self,
        channel: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = channel
            .as_deref()
            .and_then(|id| self.channels.find(id))
            .map(|channel| channel.name.clone())
            .unwrap_or_default();
        let input = menu::rename_field("Channel name", name, window, cx);
        let subscription =
            cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => this.finish_naming(window, cx),
                InputEvent::Change => cx.notify(),
                InputEvent::Focus => {}
            });
        self.channels.naming = Some(Naming {
            channel,
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn cancel_naming(&mut self, cx: &mut Context<Self>) {
        if self.channels.naming.take().is_some() {
            cx.notify();
        }
    }

    fn finish_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(naming) = self.channels.naming.take() else {
            return;
        };
        let name = naming.input.read(cx).value().trim().to_owned();
        cx.notify();
        if name.is_empty() {
            return;
        }

        match naming.channel {
            Some(id) => {
                if let Some(channel) = self.channels.find_mut(&id) {
                    channel.name.clone_from(&name);
                }
                let change = Change {
                    id: Some(&id),
                    name: Some(&name),
                    ..Change::default()
                };
                self.send_channel(change, false, window, cx);
            }
            None => {
                let harness = Settings::get(cx).bot_harness.clone();
                let change = Change {
                    name: Some(&name),
                    harness: Some(&harness),
                    ..Change::default()
                };
                self.send_channel(change, true, window, cx);
            }
        }
    }

    fn change_channel(
        &mut self,
        id: &str,
        harness: Option<&str>,
        owner: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(channel) = self.channels.find_mut(id) {
            if let Some(harness) = harness {
                channel.harness = harness.to_owned();
            }
            if let Some(owner) = owner {
                channel.owner = owner.to_owned();
            }
            channel.session = None;
        }
        self.channels.chats.remove(id);
        let change = Change {
            id: Some(id),
            harness,
            owner,
            ..Change::default()
        };
        self.send_channel(
            change,
            matches!(&self.page, Page::Channel(open) if open == id),
            window,
            cx,
        );
    }

    fn delete_channel(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if id == EVERYTHING {
            return;
        }
        self.channels.list.retain(|channel| channel.id != id);
        self.channels.starting.remove(id);
        self.channels.failed.remove(id);
        self.channels.offline.remove(id);
        self.channels.fresh.remove(id);
        if let Some(attached) = self.channels.chats.remove(id) {
            attached.chat.update(cx, |chat, cx| chat.close(cx));
        }
        self.forget_channel(id, cx);
        if matches!(&self.page, Page::Channel(open) if open == id) {
            self.open_channel(EVERYTHING.to_owned(), window, cx);
        }
        cx.notify();
    }

    pub(super) fn render_mode_switch(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::of(cx);
        let chatting = self.chatting(cx);
        let option =
            |label: &'static str, chat: bool, window: &mut Window, cx: &mut Context<Self>| {
                let active = chatting == chat;
                let tab = h_flex()
                    .id(label)
                    .flex_1()
                    .h_7()
                    .relative()
                    .justify_center()
                    .rounded_lg()
                    .text_sm()
                    .when(MOBILE, |tab| tab.h_10().text_base())
                    .text_color(if active { palette.text } else { palette.muted })
                    .child(motion::highlight(
                        "mode-selection",
                        active,
                        palette.selected,
                    ))
                    .child(div().relative().child(label))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.switch_mode(chat, window, cx);
                    }));

                motion::hovered(
                    SharedString::from(format!("mode/{label}")),
                    tab,
                    window,
                    cx,
                    move |tab, t| tab.bg(palette.hover.opacity(t)),
                )
            };

        h_flex()
            .mx_2()
            .mb_1()
            .p_0p5()
            .gap_0p5()
            .rounded_lg()
            .border_1()
            .border_color(palette.border)
            .child(option("Sessions", false, window, cx))
            .child(option("Bot", true, window, cx))
    }

    pub(super) fn render_channels(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::of(cx);
        let open = match &self.page {
            Page::Channel(id) => Some(id.clone()),
            _ => None,
        };
        let renaming = self
            .channels
            .naming
            .as_ref()
            .and_then(|naming| naming.channel.clone());
        let adding = self
            .channels
            .naming
            .as_ref()
            .filter(|naming| naming.channel.is_none())
            .map(|naming| naming.input.clone());

        let everything = self.channel_row(
            EVERYTHING,
            IconName::MessagesSquare,
            &open,
            None,
            window,
            cx,
        );
        let header = h_flex()
            .pr_1()
            .pt_3()
            .pb_1()
            .justify_between()
            .items_center()
            .child(line::heading("Channels", &palette))
            .child(
                Button::new("new-channel")
                    .ghost()
                    .xsmall()
                    .touch()
                    .icon(Icon::new(IconName::Plus))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.start_naming(None, window, cx);
                    })),
            );
        let adding = motion::presence_by(
            "channel-adding",
            adding.map(|input| (input.entity_id(), input)),
            window,
            cx,
        );
        let listed = self
            .channels
            .list
            .iter()
            .filter(|channel| channel.id != EVERYTHING)
            .map(|channel| {
                let editing = renaming.as_deref() == Some(channel.id.as_str());
                (channel.id.clone(), (channel.id.clone(), editing))
            })
            .collect();
        let rows: Vec<AnyElement> = motion::presence_list("channel-rows", listed, window, cx)
            .iter()
            .map(|phase| {
                let (id, editing) = &phase.value;
                let input = self
                    .channels
                    .naming
                    .as_ref()
                    .filter(|_| *editing)
                    .map(|naming| &naming.input);
                motion::row(
                    phase,
                    self.channel_row(id, IconName::Hash, &open, input, window, cx),
                )
            })
            .collect();

        v_flex()
            .size_full()
            .px_2()
            .pt_1()
            .child(everything)
            .child(header)
            .child(motion::band(adding, |input| {
                let muted = Palette::of(cx).muted;
                nav_entry(
                    "channel-new",
                    Icon::new(IconName::Hash).size_4().text_color(muted),
                    self.channel_name("channel-new-name", String::new(), Some(input), cx),
                    false,
                    window,
                    cx,
                    |_, _, _| {},
                )
                .into_any_element()
            }))
            .children(rows)
    }

    fn channel_name(
        &self,
        key: impl Into<SharedString>,
        label: String,
        editing: Option<&Entity<InputState>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let view = cx.entity().downgrade();
        let name = menu::inline_name(
            key.into(),
            label.into(),
            editing,
            rems(if MOBILE { 1. } else { 0.875 }),
            move |_, cx| {
                let _ = view.update(cx, |this, cx| this.cancel_naming(cx));
            },
            cx,
        );

        h_flex().flex_1().min_w_0().child(name)
    }

    fn channel_row(
        &self,
        id: &str,
        icon: IconName,
        open: &Option<String>,
        editing: Option<&Entity<InputState>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(channel) = self.channels.find(id) else {
            return div().into_any_element();
        };
        let muted = Palette::of(cx).muted;
        let active = open.as_deref() == Some(id);
        let target = id.to_owned();
        let click = cx.listener(move |this, _, window, cx| {
            this.open_channel(target.clone(), window, cx);
        });
        let name = self.channel_name(
            format!("channel-name/{id}"),
            channel.name.clone(),
            editing,
            cx,
        );
        let row = nav_entry(
            SharedString::from(format!("channel/{id}")),
            Icon::new(icon).size_4().text_color(muted),
            name,
            active,
            window,
            cx,
            click,
        );
        let menu = ChannelMenu {
            id: id.to_owned(),
            harness: channel.harness.clone(),
            harnesses: self
                .agents
                .iter()
                .map(|agent| agent.harness.clone())
                .collect(),
            move_here: self
                .home_device()
                .filter(|home| !MOBILE && !channel.owner.is_empty() && *home != channel.owner),
        };
        let view = cx.entity().downgrade();

        div()
            .id(SharedString::from(format!("channel-menu/{id}")))
            .child(row)
            .context_menu(move |popup, window, cx| menu.build(popup, &view, window, cx))
            .into_any_element()
    }

    pub(super) fn render_channel_page(
        &self,
        id: &str,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chat = self.channels.chat(id);
        let status = self.channel_status(id);
        let key = match &chat {
            Some(chat) => Ok(chat.entity_id()),
            None => Err(status.clone()),
        };
        let current = Some((key, (chat, status)));
        let shown = motion::presence_by("channel-page", current, window, cx);

        motion::swap(shown, Palette::of(cx).panel, |(chat, status)| match chat {
            Some(chat) => {
                chat.update(cx, |chat, cx| {
                    chat.set_back(back, cx);
                    chat.set_shared(false, cx);
                });
                chat.clone()
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element()
            }
            None => {
                let state = ChannelState {
                    status: status.clone(),
                };
                if !back {
                    return state.into_any_element();
                }
                let name = self
                    .channels
                    .find(id)
                    .map(|channel| channel.name.clone())
                    .unwrap_or_default();
                let leave = Button::new("channel-back")
                    .ghost()
                    .small()
                    .touch()
                    .icon(Icon::new(IconName::ArrowLeft))
                    .occlude()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.show(Page::Home, cx)));

                v_flex()
                    .size_full()
                    .child(super::header(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .child(leave)
                            .child(super::page_title(name)),
                        cx,
                    ))
                    .child(div().flex_1().min_h_0().child(state))
                    .into_any_element()
            }
        })
        .into_any_element()
    }
}

#[derive(IntoElement)]
struct ChannelState {
    status: Result<SharedString, SharedString>,
}

impl RenderOnce for ChannelState {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let (tone, text, waiting) = match self.status {
            Ok(label) => (palette.muted, label, true),
            Err(note) => (palette.danger, note, false),
        };

        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .px_6()
            .text_sm()
            .text_center()
            .text_color(tone)
            .child(Icon::new(IconName::Hash).size_5().text_color(palette.muted))
            .child(
                h_flex()
                    .gap_2()
                    .when(waiting, |row| {
                        row.child(motion::spinner(Size::XSmall, palette.muted, window))
                    })
                    .child(text),
            )
    }
}
