use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use atrix_client::SessionEntry;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Div, Entity, SharedString, Subscription, Window, div};
use serde::{Deserialize, Serialize};

use super::sidebar::nav_item;
use super::{MOBILE, Page, Workspace};
use crate::chat::{Chat, ChatEvent};
use crate::settings::Settings;
use crate::style::Palette;
use crate::{Profile, menu, motion, spawn};

const EVERYTHING: &str = "everything";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Channel {
    id: String,
    name: String,
    harness: String,
    #[serde(default)]
    session: Option<String>,
}

struct Naming {
    channel: Option<String>,
    input: Entity<InputState>,
    _subscription: Subscription,
}

pub(super) struct Channels {
    list: Vec<Channel>,
    current: String,
    chats: HashMap<String, (Entity<Chat>, Subscription)>,
    starting: HashSet<String>,
    fresh: HashSet<String>,
    failed: HashMap<String, SharedString>,
    naming: Option<Naming>,
}

impl Channels {
    pub(super) fn load(cx: &App) -> Self {
        let mut list: Vec<Channel> = data_dir(cx)
            .and_then(|dir| std::fs::read_to_string(dir.join("channels.json")).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        if !list.iter().any(|channel| channel.id == EVERYTHING) {
            list.insert(
                0,
                Channel {
                    id: EVERYTHING.to_owned(),
                    name: "Everything".to_owned(),
                    harness: Settings::get(cx).bot_harness.clone(),
                    session: None,
                },
            );
        }

        Self {
            list,
            current: EVERYTHING.to_owned(),
            chats: HashMap::new(),
            starting: HashSet::new(),
            fresh: HashSet::new(),
            failed: HashMap::new(),
            naming: None,
        }
    }

    fn save(&self, cx: &App) {
        let Some(dir) = data_dir(cx) else {
            return;
        };
        let written = serde_json::to_string_pretty(&self.list)
            .map_err(std::io::Error::other)
            .and_then(|text| std::fs::write(dir.join("channels.json"), text));
        if let Err(error) = written {
            log::warn!("cannot save channels: {error}");
        }
    }

    fn find(&self, id: &str) -> Option<&Channel> {
        self.list.iter().find(|channel| channel.id == id)
    }

    fn find_mut(&mut self, id: &str) -> Option<&mut Channel> {
        self.list.iter_mut().find(|channel| channel.id == id)
    }

    pub(super) fn chat(&self, id: &str) -> Option<Entity<Chat>> {
        self.chats.get(id).map(|(chat, _)| chat.clone())
    }

    pub(super) fn note(&self, id: &str) -> Option<SharedString> {
        self.failed.get(id).cloned()
    }
}

pub(super) fn is_channel(entry: &SessionEntry, cx: &App) -> bool {
    data_dir(cx).is_some_and(|dir| entry.cwd.starts_with(dir.join("chat")))
}

fn data_dir(cx: &App) -> Option<PathBuf> {
    cx.global::<Profile>().data_dir.clone()
}

fn folder(dir: &Path, id: &str) -> PathBuf {
    dir.join("chat").join(id)
}

impl Workspace {
    pub(super) fn chat_enabled(&self, cx: &App) -> bool {
        !MOBILE && Settings::get(cx).bot
    }

    pub(super) fn chatting(&self, cx: &App) -> bool {
        self.chatting && self.chat_enabled(cx)
    }

    pub(super) fn switch_mode(&mut self, chat: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.chatting(cx) == chat {
            return;
        }
        self.chatting = chat;

        if chat {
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

    fn ensure_channel(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.channels.chats.contains_key(id) || self.channels.starting.contains(id) {
            return;
        }
        let Some(channel) = self.channels.find(id).cloned() else {
            return;
        };

        match channel.session.clone() {
            Some(session) => self.attach_channel(&channel, session, window, cx),
            None => self.start_channel(channel, window, cx),
        }
    }

    fn start_channel(&mut self, channel: Channel, window: &mut Window, cx: &mut Context<Self>) {
        let id = channel.id.clone();
        let (Some(remote), Some(dir)) = (self.remote.clone(), data_dir(cx)) else {
            self.channels.failed.insert(
                id,
                "Cannot reach the local host. Restart Atrix and try again.".into(),
            );
            return;
        };
        self.channels.failed.remove(&id);
        self.channels.starting.insert(id.clone());

        let cwd = folder(&dir, &id);
        let harness = channel.harness;
        let host = remote.clone();
        let created = spawn(cx, async move {
            std::fs::create_dir_all(&cwd)?;
            remote
                .create(&harness, &cwd.to_string_lossy(), &[], true)
                .await
        });
        cx.spawn_in(window, async move |this, cx| {
            let created = created
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("channel start was dropped")));
            let orphan = this.update_in(cx, |this, window, cx| {
                this.channels.starting.remove(&id);
                if this.channels.find(&id).is_none() {
                    return created
                        .ok()
                        .map(|entry| spawn(cx, async move { host.close(&entry).await }));
                }
                match created {
                    Ok(entry) => {
                        if let Some(channel) = this.channels.find_mut(&id) {
                            channel.session = Some(entry.id.clone());
                        }
                        this.channels.save(cx);
                        this.channels.fresh.insert(id.clone());
                        if let Some(channel) = this.channels.find(&id).cloned() {
                            this.attach_channel(&channel, entry.id, window, cx);
                        }
                    }
                    Err(error) => {
                        log::warn!("cannot start channel: {error:#}");
                        this.channels.failed.insert(
                            id,
                            "Cannot start this channel. Make sure its harness is installed.".into(),
                        );
                    }
                }
                cx.notify();

                None
            });
            if let Ok(Some(closing)) = orphan
                && let Ok(Err(error)) = closing.await
            {
                log::warn!("cannot close the session of a deleted channel: {error:#}");
            }
        })
        .detach();
    }

    fn attach_channel(
        &mut self,
        channel: &Channel,
        session: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(remote), Some(dir)) = (self.remote.clone(), data_dir(cx)) else {
            return;
        };
        let entry = SessionEntry {
            harness: channel.harness.clone(),
            id: session,
            cwd: folder(&dir, &channel.id),
            title: Some(channel.name.clone()),
            updated_at: None,
            open: false,
            live: false,
            embeds: false,
        };
        let chat = cx.new(|cx| Chat::new(remote, entry, true, window, cx));
        let id = channel.id.clone();
        let subscription =
            cx.subscribe_in(
                &chat,
                window,
                move |this, _, event, window, cx| match event {
                    ChatEvent::Failed => {
                        let id = id.clone();
                        cx.defer_in(window, move |this, window, cx| {
                            this.renew_channel(&id, window, cx);
                        });
                    }
                    ChatEvent::Closed => {
                        this.channels.chats.remove(&id);
                        this.show(Page::Home, cx);
                    }
                    ChatEvent::Back => this.show(Page::Home, cx),
                    ChatEvent::Renamed | ChatEvent::PopOut => {}
                },
            );
        self.channels
            .chats
            .insert(channel.id.clone(), (chat, subscription));
    }

    fn renew_channel(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.channels.fresh.contains(id) {
            return;
        }
        self.channels.chats.remove(id);
        if let Some(channel) = self.channels.find_mut(id) {
            channel.session = None;
        }
        self.channels.save(cx);
        self.ensure_channel(id, window, cx);
        cx.notify();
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
        let input = cx.new(|cx| {
            let mut input = menu::field("Channel name", window, cx);
            input.set_value(name, window, cx);
            input
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if let InputEvent::PressEnter { .. } | InputEvent::Blur = event {
                this.finish_naming(window, cx);
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.channels.naming = Some(Naming {
            channel,
            input,
            _subscription: subscription,
        });
        cx.notify();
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
                    channel.name = name;
                }
                self.channels.save(cx);
            }
            None => {
                let id = format!("{:x}", jiff::Timestamp::now().as_nanosecond());
                self.channels.list.push(Channel {
                    id: id.clone(),
                    name,
                    harness: Settings::get(cx).bot_harness.clone(),
                    session: None,
                });
                self.channels.save(cx);
                self.open_channel(id, window, cx);
            }
        }
    }

    fn delete_channel(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if id == EVERYTHING {
            return;
        }
        self.channels.list.retain(|channel| channel.id != id);
        self.channels.save(cx);
        self.channels.starting.remove(id);
        self.channels.failed.remove(id);
        self.channels.fresh.remove(id);
        if let Some((chat, _)) = self.channels.chats.remove(id) {
            chat.update(cx, |chat, cx| chat.close(cx));
        }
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

        let everything = self.channel_row(EVERYTHING, IconName::MessagesSquare, &open, window, cx);
        let header = h_flex()
            .px_2()
            .pt_3()
            .pb_1()
            .justify_between()
            .items_center()
            .child(div().text_xs().text_color(palette.muted).child("Channels"))
            .child(
                Button::new("new-channel")
                    .ghost()
                    .xsmall()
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
                let row = match (editing, &self.channels.naming) {
                    (true, Some(naming)) => name_field(&naming.input, window, cx),
                    _ => self
                        .channel_row(id, IconName::Hash, &open, window, cx)
                        .into_any_element(),
                };
                motion::row(phase, row)
            })
            .collect();

        v_flex()
            .size_full()
            .px_2()
            .pt_1()
            .child(everything)
            .child(header)
            .child(motion::band(adding, |input| name_field(input, window, cx)))
            .children(rows)
    }

    fn channel_row(
        &self,
        id: &str,
        icon: IconName,
        open: &Option<String>,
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
        let row = nav_item(
            SharedString::from(format!("channel/{id}")),
            Icon::new(icon).size_4().text_color(muted),
            channel.name.clone(),
            active,
            window,
            cx,
            click,
        );
        if id == EVERYTHING {
            return row.into_any_element();
        }

        let view = cx.entity().downgrade();
        let id = id.to_owned();
        div()
            .id(SharedString::from(format!("channel-menu/{id}")))
            .child(row)
            .context_menu(move |popup, _, _| {
                let (rename, delete) = (view.clone(), view.clone());
                let (renamed, deleted) = (id.clone(), id.clone());
                popup
                    .item(
                        PopupMenuItem::new("Rename")
                            .icon(IconName::Pencil)
                            .on_click(move |_, window, cx| {
                                let id = renamed.clone();
                                let _ = rename.update(cx, |this, cx| {
                                    this.start_naming(Some(id), window, cx);
                                });
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::element(|_, _| {
                            let danger = Palette::new(None).danger;
                            h_flex()
                                .gap_2()
                                .text_color(danger)
                                .child(Icon::new(IconName::Trash).size_4().text_color(danger))
                                .child("Delete")
                        })
                        .on_click(move |_, window, cx| {
                            let _ = delete.update(cx, |this, cx| {
                                this.delete_channel(&deleted, window, cx);
                            });
                        }),
                    )
            })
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
        let note = self.channels.note(id);
        let current = Some((chat.as_ref().map(Entity::entity_id), (chat, note)));
        let shown = motion::presence_by("channel-page", current, window, cx);
        let palette = Palette::of(cx);

        motion::stage(shown, |(chat, note)| match chat {
            Some(chat) => {
                chat.update(cx, |chat, cx| {
                    chat.set_back(back, cx);
                    chat.set_shared(false, cx);
                });
                chat.clone().into_any_element()
            }
            None => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .text_sm()
                .text_color(if note.is_some() {
                    palette.danger
                } else {
                    palette.muted
                })
                .child(Icon::new(IconName::Hash).size_5().text_color(palette.muted))
                .child(note.clone().unwrap_or_else(|| "Starting".into()))
                .into_any_element(),
        })
        .into_any_element()
    }
}

fn name_field(
    input: &Entity<InputState>,
    window: &Window,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    div()
        .py_0p5()
        .child(
            menu::editable(input)
                .w_full()
                .child(menu::input(input, window, cx, |input| input.small())),
        )
        .into_any_element()
}
