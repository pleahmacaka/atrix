use std::rc::Rc;
use std::time::Duration;

use atrix_client::{EXPIRED, Member, Remote, SessionEntry, UNPAIRED};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::InputEvent;
use gpui_kit::component::{Icon, Sizable, Size, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, SharedString, Window, div, rems};

use super::{MOBILE, Page, Workspace, remembered};
use crate::chat::Chat;
use crate::compose::Place;
use crate::compose::mark::Logo;
use crate::style::Palette;
use crate::{Profile, Scanner, mention, menu, motion, spawn};

const RETRY: Duration = Duration::from_secs(2);

const RETRIES: u32 = 5;

const UNREACHABLE: &str = "Cannot reach this device. Make sure Atrix is running on it.";

const UNTRUSTED: &str =
    "This device is still new. Trust it from another device, then add devices here.";

#[derive(Clone, PartialEq)]
pub(super) enum SetupNote {
    Connecting,
    Failure(SharedString),
}

#[derive(Clone)]
pub(super) enum Listing {
    Loading,
    Failed(SharedString),
    Ready(Rc<Vec<SessionEntry>>),
}

impl PartialEq for Listing {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Loading, Self::Loading) => true,
            (Self::Failed(a), Self::Failed(b)) => a == b,
            (Self::Ready(a), Self::Ready(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

pub(super) type Listings = Vec<(Remote, bool, bool, Listing)>;

pub(super) struct Device {
    pub(super) remote: Remote,
    pub(super) listing: Listing,
    pub(super) version: Option<Option<String>>,
    pub(super) offline: bool,
    fetching: bool,
    reached: bool,
}

impl Device {
    fn new(remote: Remote, listing: Listing) -> Self {
        Self {
            remote,
            listing,
            version: None,
            offline: false,
            fetching: false,
            reached: false,
        }
    }

    pub(super) fn updated(&self, harness: &str, id: &str) -> Option<String> {
        let Listing::Ready(sessions) = &self.listing else {
            return None;
        };
        let entry = sessions
            .iter()
            .find(|entry| entry.harness == harness && entry.id == id)?;

        entry.updated_at.clone()
    }
}

pub(super) enum Manage {
    Trust,
    Unpair,
    Rename(String),
}

fn titled(entry: &SessionEntry) -> bool {
    entry
        .title
        .as_ref()
        .is_some_and(|title| !title.trim().is_empty())
}

fn failure(error: &anyhow::Error) -> &'static str {
    if error.to_string() == EXPIRED {
        EXPIRED
    } else if atrix_client::unpaired(error) {
        UNPAIRED
    } else {
        UNREACHABLE
    }
}

impl Workspace {
    fn publish_sessions(&self, cx: &mut Context<Self>) {
        let sessions = self
            .devices
            .iter()
            .filter_map(|device| match &device.listing {
                Listing::Ready(sessions) => Some(sessions.iter().map(|entry| mention::Target {
                    remote: device.remote.clone(),
                    entry: entry.clone(),
                })),
                _ => None,
            })
            .flatten()
            .collect();
        mention::publish(sessions, cx);
    }

    pub(super) fn follow_mention(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = mention::asked(cx) else {
            return;
        };
        let device = self
            .devices
            .iter()
            .position(|device| device.remote.id == target.remote.id);
        if let Some(device) = device {
            self.select(device, target.entry, window, cx);
        }
    }

    pub(super) fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.link.read(cx).value().to_string();
        if atrix_client::invite_code(&text).is_none() {
            self.setup_note = Some(SetupNote::Failure(
                "This link is not valid. Copy it again from the desktop app.".into(),
            ));
            cx.notify();
            return;
        }

        self.setup_note = Some(SetupNote::Connecting);
        cx.notify();

        let resolved = spawn(cx, async move { Remote::resolve(&text).await });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(resolved) = resolved.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| match resolved {
                Ok(remote) => {
                    this.link
                        .update(cx, |input, cx| input.set_value("", window, cx));
                    if let Some(save) = cx.global::<Profile>().save_remote.clone() {
                        save(Some(&remote));
                    }
                    this.setup_note = None;
                    this.setup_manual = false;
                    this.remote = Some(remote);
                    this.devices.clear();
                    this.refresh(cx);
                    this.load_agents(cx);
                    cx.notify();
                }
                Err(error) => {
                    log::warn!("cannot connect: {error:#}");
                    this.setup_note = Some(SetupNote::Failure(failure(&error).into()));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn scan(&mut self, setup: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scan) = cx.try_global::<Scanner>().map(|scanner| scanner.0) else {
            return;
        };
        let scanned = cx.background_spawn(async move { scan() });

        cx.spawn_in(window, async move |this, cx| {
            let scanned = scanned.await;
            let _ = this.update_in(cx, |this, window, cx| match scanned {
                Ok(Some(link)) => {
                    let input = if setup {
                        this.link.clone()
                    } else {
                        this.device_link.clone()
                    };
                    input.update(cx, |input, cx| input.set_value(link, window, cx));
                    if setup {
                        this.connect(window, cx);
                    } else {
                        this.add_device(window, cx);
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    log::warn!("cannot scan a QR code: {error}");
                    let text = "Cannot start the QR scanner. Paste the link instead.";
                    if setup {
                        this.setup_note = Some(SetupNote::Failure(text.into()));
                    } else {
                        this.pairing_note = Some(text.into());
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn add_device(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.device_link.read(cx).value().to_string();
        let Some(remote) =
            (self.remote.clone()).filter(|_| atrix_client::invite_code(&text).is_some())
        else {
            self.pairing_note =
                Some("This link is not valid. Copy it again from the other device.".into());
            cx.notify();
            return;
        };

        if remote.local.is_none() && !self.trusted_here() {
            self.pairing_note = Some(UNTRUSTED.into());
            cx.notify();
            return;
        }

        self.device_link
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.pairing_note = Some("Adding device".into());
        cx.notify();

        let paired = spawn(cx, async move { remote.pair(&text).await });
        cx.spawn(async move |this, cx| {
            let note = match paired.await {
                Ok(Ok(())) => {
                    let _ = this.update(cx, |this, _| this.adding_device = false);
                    "Device added"
                }
                Ok(Err(error)) => {
                    log::warn!("cannot add device: {error:#}");
                    failure(&error)
                }
                Err(_) => return,
            };
            let _ = this.update(cx, |this, cx| {
                this.pairing_note = Some(note.into());
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(remote) = self.remote.clone() else {
            return;
        };

        if self.devices.is_empty() {
            let listing = self.remembered.listing(&remote);
            self.devices.push(Device::new(remote.clone(), listing));
            crate::voice::route::track(vec![remote.clone()], cx);
            self.apply_roster(remembered::devices(cx), cx);
            self.sync_compose(cx);
            self.publish_sessions(cx);
            cx.notify();
        }
        self.enroll(remote, cx);
        for index in 0..self.devices.len() {
            if !self.devices[index].fetching {
                self.load(index, cx);
            }
        }
        self.touch_open(cx);
    }

    fn enroll(&self, primary: Remote, cx: &mut Context<Self>) {
        let members = spawn(cx, async move { primary.devices().await });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(members)) = members.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.roster != members {
                    remembered::keep_devices(&members, cx);
                }
                if this.apply_roster(members, cx) {
                    this.sync_compose(cx);
                    this.publish_sessions(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn load(&mut self, index: usize, cx: &mut Context<Self>) {
        self.attempt(index, 0, cx);
    }

    fn attempt(&mut self, index: usize, tries: u32, cx: &mut Context<Self>) {
        let remote = self.devices[index].remote.clone();
        let id = remote.id;
        let ask = self.devices[index].version.is_none();
        self.devices[index].fetching = true;
        let loaded = spawn(cx, async move {
            let version = async {
                if ask {
                    remote.version().await.ok()
                } else {
                    None
                }
            };
            futures::join!(remote.sessions(), version)
        });

        cx.spawn(async move |this, cx| {
            let Ok((sessions, version)) = loaded.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let Some(index) = this
                    .devices
                    .iter()
                    .position(|device| device.remote.id == id)
                else {
                    return;
                };
                this.devices[index].fetching = false;

                let device = &this.devices[index];
                let known = device.listing.clone();
                let before = (device.offline, device.version.clone());
                if sessions.is_err() {
                    this.devices[index].version = None;
                } else if version.is_some() {
                    this.devices[index].version = version;
                }
                let failed = sessions.is_err();
                let refused = (sessions.as_ref().err()).is_some_and(atrix_client::unpaired);
                if refused && index == 0 {
                    this.unlink(cx);
                    return;
                }
                this.devices[index].reached |= !failed;
                let listing = match sessions {
                    Ok(mut sessions) => {
                        this.keep_titles(index, &mut sessions, cx);
                        if let Page::Chat(chat) = &this.page
                            && chat.read(cx).key().0 == this.devices[index].remote.id.to_string()
                        {
                            chat.update(cx, |chat, cx| {
                                let before = chat.title();
                                chat.sync(&sessions);
                                if chat.title() != before {
                                    cx.notify();
                                }
                            });
                        }
                        match &known {
                            Listing::Ready(listed) if **listed == sessions => known.clone(),
                            _ => Listing::Ready(Rc::new(sessions)),
                        }
                    }
                    Err(_)
                        if tries < if index == 0 { RETRIES } else { 1 }
                            && !this.devices[index].reached =>
                    {
                        this.devices[index].fetching = true;
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(RETRY).await;
                            let _ = this.update(cx, |this, cx| {
                                if let Some(index) = this
                                    .devices
                                    .iter()
                                    .position(|device| device.remote.id == id)
                                {
                                    this.attempt(index, tries + 1, cx);
                                }
                            });
                        })
                        .detach();
                        known.clone()
                    }
                    Err(error) => {
                        log::warn!("cannot list sessions: {error:#}");
                        match &known {
                            Listing::Ready(_) if !refused => known.clone(),
                            _ => Listing::Failed(failure(&error).into()),
                        }
                    }
                };
                let relisted = listing != known;
                let device = &mut this.devices[index];
                device.offline = failed && matches!(listing, Listing::Ready(_));
                device.listing = listing;
                let moved = before != (device.offline, device.version.clone());

                if relisted {
                    this.sync_compose(cx);
                    let device = &this.devices[index];
                    if let Listing::Ready(sessions) = &device.listing {
                        this.remembered.keep(&device.remote, sessions, cx);
                    }
                    this.publish_sessions(cx);
                }
                if relisted || moved {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn unlink(&mut self, cx: &mut Context<Self>) {
        if let Some(save) = cx.global::<Profile>().save_remote.clone() {
            save(None);
        }
        self.remote = None;
        self.devices.clear();
        self.roster.clear();
        self.panes.clear();
        self.tabs.clear();
        self.recent.clear();
        self.preview = None;
        self.active = None;
        self.page = Page::Home;
        self.setup_manual = false;
        self.setup_note = Some(SetupNote::Failure(UNPAIRED.into()));
        self.publish_sessions(cx);
        crate::voice::route::track(Vec::new(), cx);
        cx.notify();
    }

    fn keep_titles(&self, index: usize, sessions: &mut [SessionEntry], cx: &Context<Self>) {
        let device = &self.devices[index];
        for entry in sessions.iter_mut().filter(|entry| !titled(entry)) {
            let known = match &device.listing {
                Listing::Ready(listed) => listed.iter().find(|known| {
                    known.harness == entry.harness && known.id == entry.id && titled(known)
                }),
                _ => None,
            };
            if let Some(known) = known {
                entry.title.clone_from(&known.title);
                continue;
            }

            let key = (
                device.remote.id.to_string(),
                entry.harness.clone(),
                entry.id.clone(),
            );
            entry.title = self
                .pane_of(&key, cx)
                .map(|chat| chat.read(cx).title())
                .filter(|title| *title != entry.label());
        }
    }

    pub(super) fn retitle(&mut self, chat: &Entity<Chat>, cx: &mut Context<Self>) {
        let (key, title) = {
            let chat = chat.read(cx);
            (chat.key(), chat.title())
        };
        let Some(device) = self
            .devices
            .iter_mut()
            .find(|device| device.remote.id.to_string() == key.0)
        else {
            return;
        };
        let Listing::Ready(sessions) = &mut device.listing else {
            return;
        };
        let Some(at) = sessions
            .iter()
            .position(|entry| entry.harness == key.1 && entry.id == key.2)
        else {
            return;
        };
        if sessions[at].label() == title {
            return;
        }

        Rc::make_mut(sessions)[at].title = Some(title);
        self.remembered.keep(&device.remote, sessions, cx);
        self.publish_sessions(cx);
        cx.notify();
    }

    fn apply_roster(&mut self, members: Vec<Member>, cx: &mut Context<Self>) -> bool {
        let before = self.remotes();
        if !members.is_empty() {
            let picked = self.finder.device.and_then(|index| self.devices.get(index));
            let picked = picked.map(|device| device.remote.id);
            let first = self.devices.first().map(|device| device.remote.id);
            self.devices.retain(|device| {
                let id = Some(device.remote.id);
                id == first || members.iter().any(|member| member.id() == id)
            });
            self.finder.device = self
                .devices
                .iter()
                .position(|device| Some(device.remote.id) == picked);
        }
        for member in &members {
            let Some(remote) = member.remote() else {
                continue;
            };
            match self
                .devices
                .iter_mut()
                .find(|known| known.remote.id == remote.id)
            {
                Some(known) => known.remote.name.clone_from(&remote.name),
                None => {
                    let listing = self.remembered.listing(&remote);
                    self.devices.push(Device::new(remote, listing));
                    self.load(self.devices.len() - 1, cx);
                }
            }
        }
        let remotes = self.remotes();
        if !members.is_empty() {
            self.remembered.retain(&remotes, cx);
        }
        let changed = self.roster != members || before != remotes;
        self.roster = members;
        crate::voice::route::track(remotes, cx);

        changed
    }

    pub(super) fn remotes(&self) -> Vec<Remote> {
        self.devices
            .iter()
            .map(|device| device.remote.clone())
            .collect()
    }

    pub(super) fn listings(&self) -> Listings {
        self.devices
            .iter()
            .enumerate()
            .map(|(index, device)| {
                (
                    device.remote.clone(),
                    self.visible(index),
                    device.offline,
                    device.listing.clone(),
                )
            })
            .collect()
    }

    pub(super) fn visible(&self, index: usize) -> bool {
        let Some(device) = self.devices.get(index) else {
            return false;
        };

        index == 0
            || self.roster.is_empty()
            || self
                .roster
                .iter()
                .any(|member| member.id() == Some(device.remote.id))
    }

    pub(super) fn member(&self, index: usize) -> Option<&Member> {
        let id = self.devices.get(index)?.remote.id;

        self.roster.iter().find(|member| member.id() == Some(id))
    }

    pub(super) fn guests(&self) -> impl Iterator<Item = &Member> {
        self.roster
            .iter()
            .filter(|member| member.present() && member.guest())
    }

    pub(super) fn trusted_here(&self) -> bool {
        let here = match atrix_client::identity() {
            Some((id, _)) => self.roster.iter().find(|member| member.id() == Some(id)),
            None => self.member(0),
        };

        here.is_some_and(|member| member.is_trusted(atrix_client::now()))
    }

    pub(super) fn manage(&mut self, action: Manage, target: String, cx: &mut Context<Self>) {
        let Some(primary) = self.devices.first().map(|device| device.remote.clone()) else {
            return;
        };

        self.device_note = None;
        let done = spawn(cx, async move {
            match action {
                Manage::Trust => primary.trust(&target).await,
                Manage::Unpair => primary.unpair(&target).await,
                Manage::Rename(name) => primary.rename(&target, &name).await,
            }
        });
        cx.spawn(async move |this, cx| {
            let Ok(done) = done.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = done {
                    log::warn!("cannot change the device: {error:#}");
                    this.device_note = Some(
                        "Only a trusted device can do this, and the device must be reachable."
                            .into(),
                    );
                }
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn start_rename(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.device_name(id).cloned() else {
            return;
        };
        if self
            .renaming
            .as_ref()
            .is_some_and(|(renaming, _)| renaming == id)
        {
            return;
        }
        let input = menu::rename_field("Device name", name, window, cx);
        self.rename_subscription = Some(cx.subscribe_in(
            &input,
            window,
            |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => this.finish_rename(window, cx),
                InputEvent::Change => cx.notify(),
                InputEvent::Focus => {}
            },
        ));
        self.renaming = Some((id.to_owned(), input));
        cx.notify();
    }

    fn device_name(&mut self, id: &str) -> Option<&mut String> {
        let device = (self.devices.iter_mut()).find(|device| device.remote.id.to_string() == id);
        if let Some(device) = device {
            return Some(&mut device.remote.name);
        }

        (self.roster.iter_mut())
            .find(|member| (member.id()).is_some_and(|known| known.to_string() == id))
            .map(|member| &mut member.name)
    }

    pub(super) fn finish_rename(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some((id, input)) = self.renaming.take() else {
            return;
        };
        let name = input.read(cx).value().trim().to_owned();
        if let Some(known) = self.device_name(&id).filter(|_| !name.is_empty()) {
            known.clone_from(&name);
            self.manage(Manage::Rename(name), id, cx);
        }
        cx.notify();
    }

    pub(super) fn places(&self, cx: &App) -> Vec<Place> {
        self.devices
            .iter()
            .map(|device| Place {
                remote: device.remote.clone(),
                folders: recent_folders(&device.listing, cx),
            })
            .collect()
    }

    pub(super) fn render_setup(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = Palette::of(cx);
        let scanner = cx.has_global::<Scanner>();
        let reduce = cx.reduce_motion();
        let notes = motion::presence("setup-note", self.setup_note.clone(), window, cx);
        let mode = motion::presence("setup-mode", Some(self.setup_manual), window, cx);

        let body = motion::blend(mode, |manual| {
            if !*manual {
                v_flex()
                    .w_full()
                    .gap_3()
                    .when(scanner, |column| {
                        column.child(
                            Button::new("scan")
                                .primary()
                                .large()
                                .h_12()
                                .w_full()
                                .icon(Icon::new(IconName::ScanQrCode))
                                .label("Scan QR code")
                                .cursor_pointer()
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.scan(true, window, cx)),
                                ),
                        )
                    })
                    .child(
                        Button::new("enter-code")
                            .outline()
                            .large()
                            .h_12()
                            .w_full()
                            .icon(Icon::new(IconName::Link))
                            .label("Enter code")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.setup_manual = true;
                                this.link.update(cx, |input, cx| input.focus(window, cx));
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            } else {
                v_flex()
                    .w_full()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(menu::editable(&self.link).flex_1().child(menu::input(
                                &self.link,
                                window,
                                cx,
                                |input| input.large(),
                            )))
                            .child(
                                Button::new("connect")
                                    .outline()
                                    .large()
                                    .h_10()
                                    .label("Connect")
                                    .cursor_pointer()
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.connect(window, cx)),
                                    ),
                            ),
                    )
                    .child(
                        Button::new("setup-back")
                            .ghost()
                            .icon(Icon::new(IconName::ArrowLeft))
                            .label("Back")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.setup_manual = false;
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            }
        });
        let body = if reduce {
            body.into_any_element()
        } else {
            motion::rise(body, "setup-actions").into_any_element()
        };
        let inner = v_flex()
            .w_full()
            .max_w(rems(22.))
            .items_center()
            .gap_10()
            .child(Logo::new(if MOBILE { 60. } else { 72. }))
            .child(body)
            .child(motion::band(notes, |note| match note {
                SetupNote::Connecting => h_flex()
                    .gap_2()
                    .items_center()
                    .text_sm()
                    .text_color(palette.muted)
                    .child(motion::spinner(Size::XSmall, palette.muted, window))
                    .child("Connecting")
                    .into_any_element(),
                SetupNote::Failure(message) => div()
                    .text_sm()
                    .text_center()
                    .text_color(palette.danger)
                    .child(message.clone())
                    .into_any_element(),
            }));

        v_flex()
            .size_full()
            .bg(palette.panel)
            .text_color(palette.text)
            .px_6()
            .py_8()
            .items_center()
            .justify_center()
            .child(inner)
    }
}

fn recent_folders(listing: &Listing, cx: &App) -> Vec<String> {
    let Listing::Ready(sessions) = listing else {
        return Vec::new();
    };
    let mut folders: Vec<String> = Vec::new();

    let own =
        |entry: &&SessionEntry| entry.remote.is_none() && !super::channels::is_channel(entry, cx);
    for entry in sessions.iter().filter(own) {
        let folder = entry.cwd.display().to_string();
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }

    folders
}
