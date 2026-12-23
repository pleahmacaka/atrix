use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use atrix_client::bot::{Change, Channel, EVERYTHING, Refused};
use atrix_client::{Remote, SessionEntry};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Global, SharedString, Window};

use super::{Attached, Workspace};
use crate::chat::{Chat, ChatEvent};
use crate::spawn;
use crate::workspace::Page;

const EVERY: Duration = Duration::from_secs(3);

const IDLE: usize = 10;

const REACH: Duration = Duration::from_secs(5);

const OPENING: Duration = Duration::from_secs(120);

const MISSES: usize = 3;

const UNLISTED: &str =
    "Cannot load channels from this device's host. Restart Atrix, then try again.";

const DELETED: &str = "This channel was deleted. Pick another channel.";

#[derive(Default)]
struct ChannelSessions(Rc<HashSet<String>>);

impl Global for ChannelSessions {}

pub(in crate::workspace) fn known(cx: &App) -> Rc<HashSet<String>> {
    cx.try_global::<ChannelSessions>()
        .map(|known| known.0.clone())
        .unwrap_or_default()
}

fn offline(name: &str) -> SharedString {
    format!("{name} is offline. Start Atrix on {name} to use this channel.").into()
}

impl Workspace {
    pub(in crate::workspace) fn watch_channels(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.channels.watching {
            return;
        }
        self.channels.watching = true;

        cx.spawn_in(window, async move |this, cx| {
            for tick in 0usize.. {
                let asked = this.update(cx, |this, cx| {
                    let due = this.chatting(cx) || (this.chat_enabled(cx) && tick % IDLE == 0);
                    let remote = this.remote.clone().filter(|_| due)?;

                    Some(spawn(cx, async move { remote.channels().await }))
                });
                let listed = match asked {
                    Ok(Some(listed)) => listed.await.ok(),
                    Ok(None) => None,
                    Err(_) => break,
                };
                if let Some(listed) = listed {
                    let applied = this.update_in(cx, |this, window, cx| match listed {
                        Ok(listed) => {
                            if this.channels.unlisted.take().is_some() {
                                cx.notify();
                            }
                            this.apply_channels(listed, window, cx);
                        }
                        Err(error) => {
                            log::warn!("cannot list channels: {error:#}");
                            if this.channels.unlisted.is_none() {
                                this.channels.unlisted = Some(UNLISTED.into());
                                cx.notify();
                            }
                        }
                    });
                    if applied.is_err() {
                        break;
                    }
                }
                cx.background_executor().timer(EVERY).await;
            }
        })
        .detach();
    }

    fn apply_channels(
        &mut self,
        listed: Vec<Channel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stale: Vec<String> = self
            .channels
            .chats
            .iter()
            .filter(|(id, attached)| {
                listed
                    .iter()
                    .find(|channel| channel.id == **id)
                    .is_none_or(|channel| !attached.serves(channel))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in &stale {
            let deleted = !listed.iter().any(|channel| channel.id == *id);
            if let Some(attached) = self.channels.chats.remove(id)
                && deleted
            {
                attached.chat.update(cx, |chat, cx| chat.close(cx));
            }
        }

        let sessions: HashSet<String> = listed
            .iter()
            .filter_map(|channel| channel.session.clone())
            .collect();
        let regrouped = *known(cx) != sessions;
        if regrouped {
            cx.set_global(ChannelSessions(Rc::new(sessions)));
        }
        let changed = regrouped || self.channels.list != listed;
        self.channels.list = listed;

        let Page::Channel(open) = &self.page else {
            if changed || !stale.is_empty() {
                cx.notify();
            }
            return;
        };
        let open = open.clone();
        let status = self.channel_status(&open);
        if self.channels.find(&open).is_none() {
            self.open_channel(EVERYTHING.to_owned(), window, cx);
        } else if !self.channels.failed.contains_key(&open) || self.channels.offline.contains(&open)
        {
            self.ensure_channel(&open, window, cx);
        }
        self.check_owner(&open, window, cx);
        if changed || !stale.is_empty() || self.channel_status(&open) != status {
            cx.notify();
        }
    }

    fn check_owner(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(attached) = self.channels.chats.get(id) else {
            return;
        };
        if self.channels.pinging || Some(&attached.owner) == self.home_device().as_ref() {
            return;
        }
        let Some(owner) = self
            .devices
            .iter()
            .map(|device| device.remote.clone())
            .find(|remote| remote.id.to_string() == attached.owner)
        else {
            return;
        };
        self.channels.pinging = true;

        let id = id.to_owned();
        let remote = owner.clone();
        let answered = spawn(cx, async move {
            tokio::time::timeout(REACH, remote.version())
                .await
                .is_ok_and(|answer| answer.is_ok())
        });
        cx.spawn_in(window, async move |this, cx| {
            let reached = answered.await.unwrap_or(true);
            let _ = this.update(cx, |this, cx| {
                this.channels.pinging = false;
                if reached {
                    this.channels.missed.remove(&id);
                    return;
                }
                let missed = this.channels.missed.entry(id.clone()).or_default();
                *missed += 1;
                if *missed < MISSES {
                    return;
                }
                this.channels.missed.remove(&id);
                this.channels.chats.remove(&id);
                this.channels.offline.insert(id.clone());
                this.channels.failed.insert(id, offline(&owner.name));
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn channel_status(&self, id: &str) -> Result<SharedString, SharedString> {
        if let Some(note) = self.channels.failed.get(id) {
            return Err(note.clone());
        }
        if let Some(unlisted) = &self.channels.unlisted {
            return Err(unlisted.clone());
        }
        let Some(channel) = self.channels.find(id) else {
            return Err(DELETED.into());
        };
        if channel.owner.is_empty() {
            return Ok("Connecting".into());
        }
        let device = self
            .owner(channel)
            .map(|remote| remote.name)
            .unwrap_or_default();

        Ok(format!("Starting {} on {device}", channel.harness).into())
    }

    fn owner(&self, channel: &Channel) -> Result<Remote, SharedString> {
        self.devices
            .iter()
            .map(|device| &device.remote)
            .find(|remote| remote.id.to_string() == channel.owner)
            .cloned()
            .ok_or_else(|| {
                "The device that runs this channel is not paired. Pair it again, then open this channel."
                    .into()
            })
    }

    pub(super) fn ensure_channel(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.channels.chats.contains_key(id) || self.channels.starting.contains(id) {
            return;
        }
        let Some(channel) = self.channels.find(id).cloned() else {
            return;
        };
        if channel.owner.is_empty() {
            return;
        }

        match self.owner(&channel) {
            Ok(owner) => self.start_channel(channel, owner, false, window, cx),
            Err(note) => {
                self.channels.failed.insert(channel.id.clone(), note);
                self.channels.offline.insert(channel.id);
            }
        }
    }

    fn start_channel(
        &mut self,
        channel: Channel,
        owner: Remote,
        fresh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = channel.id.clone();
        if !self.channels.offline.contains(&id) {
            self.channels.failed.remove(&id);
        }
        self.channels.starting.insert(id.clone());

        let remote = owner.clone();
        let asked = id.clone();
        let harness = channel.harness.clone();
        let opened = spawn(cx, async move {
            let reached = tokio::time::timeout(REACH, remote.version()).await;
            anyhow::ensure!(
                matches!(reached, Ok(Ok(_))),
                "{} did not answer",
                remote.name
            );

            match tokio::time::timeout(OPENING, remote.open_channel(&asked, fresh)).await {
                Ok(opened) => opened,
                Err(_) => Err(Refused(format!(
                    "{harness} did not start on {} in time. Open this channel again.",
                    remote.name
                ))
                .into()),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let opened = opened
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("channel start was dropped")));
            let _ = this.update_in(cx, |this, window, cx| {
                this.channels.starting.remove(&id);
                if this.channels.find(&id).is_none() {
                    return;
                }
                match opened {
                    Ok(entry) => {
                        if fresh {
                            this.channels.fresh.insert(id.clone());
                        }
                        if let Some(known) = this.channels.find_mut(&id) {
                            known.session = Some(entry.id.clone());
                        }
                        this.attach_channel(&id, owner, entry, window, cx);
                    }
                    Err(error) => {
                        log::warn!("cannot open channel: {error:#}");
                        let note = match error.downcast_ref::<Refused>() {
                            Some(refused) => refused.0.clone().into(),
                            None => {
                                this.channels.offline.insert(id.clone());
                                offline(&owner.name)
                            }
                        };
                        this.channels.failed.insert(id, note);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn attach_channel(
        &mut self,
        id: &str,
        owner: Remote,
        entry: SessionEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(channel) = self.channels.find(id).cloned() else {
            return;
        };
        let session = entry.id.clone();
        let entry = SessionEntry {
            title: Some(channel.name.clone()),
            ..entry
        };
        let chat = cx.new(|cx| Chat::new(owner, entry, None, true, window, cx));
        let watched = id.to_owned();
        let subscription = cx.subscribe_in(&chat, window, move |this, _, event, window, cx| {
            let id = watched.clone();
            match event {
                ChatEvent::Failed => {
                    cx.defer_in(window, move |this, window, cx| {
                        this.renew_channel(&id, window, cx);
                    });
                }
                ChatEvent::Closed => {
                    this.channels.chats.remove(&id);
                    if matches!(&this.page, Page::Channel(open) if *open == id) {
                        this.ensure_channel(&id, window, cx);
                    }
                    cx.notify();
                }
                ChatEvent::Back => this.show(Page::Home, cx),
                ChatEvent::Renamed | ChatEvent::Titled | ChatEvent::PopOut | ChatEvent::Sent => {}
            }
        });

        self.channels.chats.insert(
            channel.id.clone(),
            Attached {
                chat,
                owner: channel.owner,
                harness: channel.harness,
                session,
                _subscription: subscription,
            },
        );
    }

    fn renew_channel(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.channels.fresh.contains(id) || self.channels.starting.contains(id) {
            return;
        }
        self.channels.chats.remove(id);
        let Some(channel) = self.channels.find(id).cloned() else {
            return;
        };
        match self.owner(&channel) {
            Ok(owner) => self.start_channel(channel, owner, true, window, cx),
            Err(note) => {
                self.channels.failed.insert(channel.id.clone(), note);
                self.channels.offline.insert(channel.id);
            }
        }
        cx.notify();
    }

    pub(super) fn send_channel(
        &mut self,
        change: Change<'_>,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = self.remote.clone() else {
            return;
        };
        let (id, name, harness, owner) = (
            change.id.map(str::to_owned),
            change.name.map(str::to_owned),
            change.harness.map(str::to_owned),
            change.owner.map(str::to_owned),
        );
        let sent = spawn(cx, async move {
            let change = Change {
                id: id.as_deref(),
                name: name.as_deref(),
                harness: harness.as_deref(),
                owner: owner.as_deref(),
            };
            remote.put_channel(&change).await
        });

        cx.spawn_in(window, async move |this, cx| {
            let Ok(sent) = sent.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| match sent {
                Ok(channel) => {
                    let id = channel.id.clone();
                    match this.channels.find_mut(&id) {
                        Some(known) => *known = channel,
                        None => this.channels.list.push(channel),
                    }
                    if open {
                        this.open_channel(id, window, cx);
                    }
                    cx.notify();
                }
                Err(error) => log::warn!("cannot save the channel: {error:#}"),
            });
        })
        .detach();
    }

    pub(super) fn forget_channel(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(remote) = self.remote.clone() else {
            return;
        };
        let id = id.to_owned();
        let dropped = spawn(cx, async move { remote.drop_channel(&id).await });
        cx.spawn(async move |_, _| {
            if let Ok(Err(error)) = dropped.await {
                log::warn!("cannot delete the channel: {error:#}");
            }
        })
        .detach();
    }

    pub(super) fn home_device(&self) -> Option<String> {
        self.remote.as_ref().map(|remote| remote.id.to_string())
    }
}
