use std::rc::Rc;
use std::time::Duration;

use atrix_client::{Member, Remote, SessionEntry};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::InputEvent;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, Window, div, rems};

use super::{MOBILE, Page, Workspace};
use crate::compose::Place;
use crate::compose::mark::Logo;
use crate::style::Palette;
use crate::{Profile, Scanner, mention, menu, motion, spawn};

const RETRY: Duration = Duration::from_secs(2);

const RETRIES: u32 = 5;

const UNREACHABLE: &str = "Cannot reach this device. Make sure Atrix is running on it.";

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

pub(super) struct Device {
    pub(super) remote: Remote,
    pub(super) listing: Listing,
    pub(super) version: Option<Option<String>>,
    fetching: bool,
}

impl Device {
    fn new(remote: Remote) -> Self {
        Self {
            remote,
            listing: Listing::Loading,
            version: None,
            fetching: false,
        }
    }
}

pub(super) enum Manage {
    Trust,
    Unpair,
    Rename(String),
}

fn failure(error: &anyhow::Error) -> &'static str {
    if error.to_string() == atrix_client::EXPIRED {
        atrix_client::EXPIRED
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
        if !Remote::is_link(&text) {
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
                        save(&remote);
                    }
                    this.setup_note = None;
                    this.setup_manual = false;
                    this.remote = Some(remote);
                    this.devices.clear();
                    this.refresh(cx);
                    this.load_agents(cx);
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
        let (Some(remote), true) = (self.remote.clone(), Remote::is_link(&text)) else {
            self.pairing_note =
                Some("This link is not valid. Copy it again from the other device.".into());
            cx.notify();
            return;
        };

        self.device_link
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.pairing_note = Some("Adding device".into());
        cx.notify();

        let paired = spawn(cx, async move {
            let device = Remote::resolve(&text).await?;
            remote.pair(&device).await
        });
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
            });
        })
        .detach();
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(remote) = self.remote.clone() else {
            return;
        };

        if self.devices.is_empty() {
            self.devices.push(Device::new(remote.clone()));
            crate::voice::route::track(vec![remote], cx);
        }
        for index in 0..self.devices.len() {
            if !self.devices[index].fetching {
                self.load(index, cx);
            }
        }
        self.mark_open(cx);
        cx.notify();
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
            futures::join!(remote.sessions(), remote.devices(), version)
        });

        cx.spawn(async move |this, cx| {
            let Ok((sessions, devices, version)) = loaded.await else {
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

                if sessions.is_err() {
                    this.devices[index].version = None;
                } else if version.is_some() {
                    this.devices[index].version = version;
                }
                this.devices[index].listing = match sessions {
                    Ok(sessions) => {
                        if let Page::Chat(chat) = &this.page
                            && chat.read(cx).key().0 == this.devices[index].remote.id.to_string()
                        {
                            chat.update(cx, |chat, cx| {
                                chat.sync(&sessions);
                                cx.notify();
                            });
                        }
                        Listing::Ready(Rc::new(sessions))
                    }
                    Err(_)
                        if tries < if index == 0 { RETRIES } else { 1 }
                            && matches!(this.devices[index].listing, Listing::Loading) =>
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
                        Listing::Loading
                    }
                    Err(error) => {
                        log::warn!("cannot list sessions: {error:#}");
                        Listing::Failed(UNREACHABLE.into())
                    }
                };

                if let (0, Ok(members)) = (index, devices) {
                    this.apply_roster(members, cx);
                }
                this.sync_compose(cx);
                this.publish_sessions(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_roster(&mut self, members: Vec<Member>, cx: &mut Context<Self>) {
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
                    self.devices.push(Device::new(remote));
                    self.load(self.devices.len() - 1, cx);
                }
            }
        }
        self.roster = members;
        let remotes = self.devices.iter().map(|device| device.remote.clone());
        crate::voice::route::track(remotes.collect(), cx);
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

    pub(super) fn primary_trusted(&self) -> bool {
        self.member(0)
            .is_some_and(|member| member.is_trusted(atrix_client::now()))
    }

    pub(super) fn manage(&mut self, action: Manage, index: usize, cx: &mut Context<Self>) {
        let (Some(primary), Some(target)) = (
            self.devices.first().map(|device| device.remote.clone()),
            self.devices
                .get(index)
                .map(|device| device.remote.id.to_string()),
        ) else {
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
            });
        })
        .detach();
    }

    pub(super) fn start_rename(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(device) = self.devices.get(index) else {
            return;
        };

        let id = device.remote.id.to_string();
        if self
            .renaming
            .as_ref()
            .is_some_and(|(renaming, _)| *renaming == id)
        {
            return;
        }
        let input = menu::rename_field("Device name", device.remote.name.clone(), window, cx);
        self.rename_subscription = Some(cx.subscribe_in(
            &input,
            window,
            |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => this.finish_rename(window, cx),
                InputEvent::Change => cx.notify(),
                InputEvent::Focus => {}
            },
        ));
        self.renaming = Some((id, input));
        cx.notify();
    }

    pub(super) fn finish_rename(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some((id, input)) = self.renaming.take() else {
            return;
        };
        let name = input.read(cx).value().trim().to_owned();
        let index = self
            .devices
            .iter()
            .position(|device| device.remote.id.to_string() == id);

        if let Some(index) = index
            && !name.is_empty()
        {
            self.devices[index].remote.name.clone_from(&name);
            self.manage(Manage::Rename(name), index, cx);
        }
        cx.notify();
    }

    pub(super) fn places(&self) -> Vec<Place> {
        self.devices
            .iter()
            .map(|device| Place {
                remote: device.remote.clone(),
                folders: recent_folders(&device.listing),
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
                    .child(Spinner::new().xsmall().color(palette.muted))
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

fn recent_folders(listing: &Listing) -> Vec<String> {
    let Listing::Ready(sessions) = listing else {
        return Vec::new();
    };
    let mut folders: Vec<String> = Vec::new();

    for entry in sessions.iter().filter(|entry| entry.remote.is_none()) {
        let folder = entry.cwd.display().to_string();
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }

    folders
}
