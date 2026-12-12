mod finder;
mod panes;
mod preferences;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use atrix_client::{Agent, Member, Remote, SessionEntry};
use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::color_picker::{ColorPickerEvent, ColorPickerState};
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::resizable::HandleEdge;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::shimmer::ShimmerText;
use gpui_kit::component::slider::{SliderEvent, SliderState, SliderValue};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme, Colorize, Icon, Sizable, StyledExt, TitleBar, WindowExt, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnimationExt, AnyElement, Axis, Context, DragMoveEvent, Entity, EntityId, FocusHandle,
    Image, ImageFormat, KeyDownEvent, MouseButton, ObjectFit, SharedString, StyleRefinement,
    Subscription, UniformListScrollHandle, WeakEntity, Window, div, img, px, relative, rems,
    uniform_list,
};

use self::finder::Finder;
use self::panes::{DraggedSession, Pane, SIDEBAR_RANGE, SidebarEdge, Zone};
use crate::autoscroll::{self, Autoscroll};
use crate::chat::Chat;
use crate::compose::{Compose, ComposeEvent, Place};
use crate::onboarding::{Onboarding, OnboardingEvent};
use crate::seen::Seen;
use crate::settings::{Group, MAX_SCALE, MIN_SCALE, Settings, Show};
use crate::smooth::Smooth;
use crate::style::{Palette, badge};
use crate::{FindSessions, NewSession, Profile, Scanner, SearchSessions, spawn};
use crate::{agents, menu, motion, update};

pub(crate) use preferences::ACCENTS;
pub use preferences::Section;

const WIDE: f32 = 760.;

pub(crate) const MOBILE: bool = cfg!(any(target_os = "android", target_os = "ios"));

const POLL: Duration = Duration::from_secs(20);

const UPDATE_CHECK: Duration = Duration::from_secs(6 * 60 * 60);

const AGENTS_CHECK: Duration = Duration::from_secs(5 * 60);

const STACK: usize = 5;

#[derive(Clone)]
enum Upgrade {
    Current,
    Ready(SharedString),
    Installing,
    Failed(SharedString),
}

const RETRY: Duration = Duration::from_secs(2);

const PEEK_GRACE: Duration = Duration::from_millis(300);

const QUICK_ACTIONS: [(IconName, &str); 4] = [
    (IconName::SquarePen, "New session"),
    (IconName::Search, "Search sessions"),
    (IconName::Settings, "Open settings"),
    (IconName::PanelLeft, "Toggle sidebar"),
];

const RETRIES: u32 = 5;

const UNREACHABLE: &str = "Cannot reach this device. Make sure Atrix is running on it.";

fn failure(error: &anyhow::Error) -> &'static str {
    if error.to_string() == atrix_client::EXPIRED {
        atrix_client::EXPIRED
    } else {
        UNREACHABLE
    }
}

#[derive(Clone)]
enum Listing {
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

#[derive(PartialEq)]
struct RowsKey {
    devices: Vec<(Remote, bool, Listing)>,
    selected: Option<(String, String, String)>,
    show: Show,
    group: Group,
    seen: u64,
    collapsed: HashSet<String>,
    fresh: HashMap<String, Instant>,
}

type Rows = (Rc<Vec<Row>>, Rc<Vec<Row>>);

struct Device {
    remote: Remote,
    listing: Listing,
}

enum Row {
    Group {
        icon: Box<Icon>,
        name: SharedString,
        link: Option<String>,
        id: String,
        collapsed: bool,
    },
    Note(SharedString),
    Session {
        device: usize,
        entry: SessionEntry,
        local: bool,
        pinned: bool,
        selected: bool,
        unread: bool,
        fresh: Option<Instant>,
    },
}

enum Manage {
    Trust,
    Unpair,
    Rename(String),
}

enum Page {
    Home,
    Chat(Entity<Chat>),
    New(Entity<Compose>),
    Settings(Section),
    Search,
}

pub struct Workspace {
    remote: Option<Remote>,
    devices: Vec<Device>,
    generation: usize,
    page: Page,
    panes: Vec<Vec<Pane>>,
    active: Option<EntityId>,
    drop_zone: Option<(Option<EntityId>, Zone)>,
    sidebar: bool,
    peek: bool,
    peek_inside: bool,
    smooth: Smooth,
    finder: Finder,
    sidebar_width: f32,
    focus: FocusHandle,
    search: Entity<CommandState>,
    link: Entity<InputState>,
    device_link: Entity<InputState>,
    list: UniformListScrollHandle,
    pairing_note: Option<SharedString>,
    setup_note: Option<SharedString>,
    section_open: bool,
    seen: Seen,
    collapsed: HashSet<String>,
    roster: Vec<Member>,
    renaming: Option<(String, Entity<InputState>)>,
    device_note: Option<SharedString>,
    rename_subscription: Option<Subscription>,
    opacity: Entity<SliderState>,
    grain: Entity<SliderState>,
    ui_scale: Entity<SliderState>,
    text_scale: Entity<SliderState>,
    accent: Entity<ColorPickerState>,
    serial: usize,
    fresh: HashMap<String, Instant>,
    rows: RefCell<Option<(RowsKey, Rows)>>,
    autoscroll: Option<Autoscroll>,
    upgrade: Upgrade,
    compose: Option<Entity<Compose>>,
    compose_subscription: Option<Subscription>,
    agents: Rc<Vec<Agent>>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(remote: Option<Remote>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| CommandState::new(window, cx));
        let link = cx.new(|cx| menu::field("atrix://...", window, cx));
        let device_link = cx.new(|cx| menu::field("atrix://...", window, cx));
        let settings = Settings::get(cx).clone();
        let opacity = cx.new(|_| {
            SliderState::new()
                .min(20.)
                .max(100.)
                .default_value(settings.opacity * 100.)
        });
        let grain = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(100.)
                .default_value(settings.grain * 100.)
        });
        let ui_scale = cx.new(|_| scale_slider(settings.ui_scale()));
        let text_scale = cx.new(|_| scale_slider(settings.text_scale()));
        let accent = cx.new(|cx| {
            let state = ColorPickerState::new(window, cx);
            match settings.accent() {
                Some(color) => state.default_value(color),
                None => state,
            }
        });
        let (finder, finding) = Finder::new(window, cx);
        let subscriptions = vec![
            finding,
            cx.subscribe_in(&opacity, window, |this, _, event, window, cx| {
                let (SliderEvent::Change(SliderValue::Single(value))
                | SliderEvent::Release(SliderValue::Single(value))) = *event
                else {
                    return;
                };
                this.change(window, cx, |settings| settings.opacity = value / 100.);
            }),
            cx.subscribe_in(&grain, window, |this, _, event, window, cx| {
                let (SliderEvent::Change(SliderValue::Single(value))
                | SliderEvent::Release(SliderValue::Single(value))) = *event
                else {
                    return;
                };
                this.change(window, cx, |settings| settings.grain = value / 100.);
            }),
            cx.subscribe_in(&ui_scale, window, |this, _, event, window, cx| {
                if let SliderEvent::Release(SliderValue::Single(value)) = *event {
                    this.change(window, cx, |settings| settings.ui_scale = value / 100.);
                }
            }),
            cx.subscribe_in(&text_scale, window, |this, _, event, window, cx| {
                if let SliderEvent::Release(SliderValue::Single(value)) = *event {
                    this.change(window, cx, |settings| settings.text_scale = value / 100.);
                }
            }),
            cx.subscribe_in(&accent, window, |this, _, event, window, cx| {
                let ColorPickerEvent::Change(color) = event;
                let hex = color.map(|color| color.to_hex());
                this.change(window, cx, |settings| settings.accent = hex);
            }),
            cx.subscribe_in(&link, window, |this, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.connect(window, cx);
                }
            }),
            cx.subscribe_in(&device_link, window, |this, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.add_device(window, cx);
                }
            }),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);

        let mut workspace = Self {
            remote,
            devices: Vec::new(),
            generation: 0,
            page: Page::Home,
            panes: Vec::new(),
            active: None,
            drop_zone: None,
            sidebar: true,
            peek: false,
            peek_inside: false,
            smooth: Smooth::default(),
            finder,
            sidebar_width: settings.sidebar,
            focus,
            search,
            link,
            device_link,
            list: UniformListScrollHandle::new(),
            pairing_note: None,
            setup_note: None,
            section_open: false,
            seen: Seen::load(cx.global::<Profile>().data_dir.as_ref()),
            collapsed: HashSet::new(),
            roster: Vec::new(),
            renaming: None,
            device_note: None,
            rename_subscription: None,
            opacity,
            grain,
            ui_scale,
            text_scale,
            accent,
            serial: 0,
            fresh: HashMap::new(),
            rows: RefCell::new(None),
            autoscroll: None,
            upgrade: Upgrade::Current,
            compose: None,
            compose_subscription: None,
            agents: Rc::new(Vec::new()),
            _subscriptions: subscriptions,
        };
        workspace.refresh(cx);
        cx.spawn(async move |this, cx| {
            loop {
                if this.update(cx, |this, cx| this.load_agents(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(AGENTS_CHECK).await;
            }
        })
        .detach();
        if !MOBILE && workspace.remote.is_some() && !Settings::get(cx).onboarded {
            let view = cx.entity().downgrade();
            window.defer(cx, move |window, cx| {
                let _ = view.update(cx, |this, cx| this.onboard(window, cx));
            });
        }
        let runtime = cx.global::<crate::Runtime>().0.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let latest = match runtime.spawn_blocking(update::latest).await {
                    Ok(Ok(latest)) => latest,
                    Ok(Err(error)) => {
                        log::info!("cannot check for updates: {error:#}");
                        None
                    }
                    _ => None,
                };
                let alive = this.update(cx, |this, cx| {
                    if let (Some(version), Upgrade::Current) = (latest, &this.upgrade) {
                        this.upgrade = Upgrade::Ready(version.into());
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(UPDATE_CHECK).await;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        workspace
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.link.read(cx).value().to_string();
        if !Remote::is_link(&text) {
            self.setup_note =
                Some("This link is not valid. Copy it again from the desktop app.".into());
            cx.notify();
            return;
        }

        self.setup_note = Some("Connecting".into());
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
                    this.remote = Some(remote);
                    this.devices.clear();
                    this.refresh(cx);
                }
                Err(error) => {
                    log::warn!("cannot connect: {error:#}");
                    this.setup_note = Some(failure(&error).into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn scan(&mut self, setup: bool, window: &mut Window, cx: &mut Context<Self>) {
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
                    let note = Some("Cannot start the QR scanner. Paste the link instead.".into());
                    if setup {
                        this.setup_note = note;
                    } else {
                        this.pairing_note = note;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn add_device(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                Ok(Ok(())) => "Device added",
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

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(remote) = self.remote.clone() else {
            return;
        };

        self.generation += 1;
        if self.devices.is_empty() {
            self.devices.push(Device {
                remote,
                listing: Listing::Loading,
            });
        }
        for index in 0..self.devices.len() {
            self.load(index, cx);
        }
        self.mark_open(cx);
        cx.notify();
    }

    fn load(&mut self, index: usize, cx: &mut Context<Self>) {
        self.attempt(index, 0, cx);
    }

    fn attempt(&mut self, index: usize, tries: u32, cx: &mut Context<Self>) {
        let remote = self.devices[index].remote.clone();
        let generation = self.generation;
        let loaded = spawn(cx, async move {
            futures::join!(remote.sessions(), remote.devices())
        });

        cx.spawn(async move |this, cx| {
            let Ok((sessions, devices)) = loaded.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }

                if !matches!(this.devices[index].listing, Listing::Ready(_)) {
                    let id = this.devices[index].remote.id.to_string();
                    this.fresh.insert(id, Instant::now());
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
                        if tries < RETRIES
                            && matches!(this.devices[index].listing, Listing::Loading) =>
                    {
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(RETRY).await;
                            let _ = this.update(cx, |this, cx| {
                                if this.generation == generation {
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
                    self.devices.push(Device {
                        remote,
                        listing: Listing::Loading,
                    });
                    self.load(self.devices.len() - 1, cx);
                }
            }
        }
        self.roster = members;
    }

    fn visible(&self, index: usize) -> bool {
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

    fn member(&self, index: usize) -> Option<&Member> {
        let id = self.devices.get(index)?.remote.id;

        self.roster.iter().find(|member| member.id() == Some(id))
    }

    fn primary_trusted(&self) -> bool {
        self.member(0)
            .is_some_and(|member| member.is_trusted(atrix_client::now()))
    }

    fn manage(&mut self, action: Manage, index: usize, cx: &mut Context<Self>) {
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

    fn start_rename(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(device) = self.devices.get(index) else {
            return;
        };

        let name = device.remote.name.clone();
        let input = cx.new(|cx| {
            let mut input = menu::field("Device name", window, cx);
            input.set_value(name, window, cx);
            input
        });
        let id = device.remote.id.to_string();
        self.rename_subscription =
            Some(
                cx.subscribe_in(&input, window, move |this, _, event, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        this.finish_rename(window, cx);
                    }
                }),
            );
        input.update(cx, |input, cx| input.focus(window, cx));
        self.renaming = Some((id, input));
        cx.notify();
    }

    fn finish_rename(&mut self, _: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn load_agents(&mut self, cx: &mut Context<Self>) {
        let Some(remote) = self.devices.first().map(|device| device.remote.clone()) else {
            return;
        };

        let listed = spawn(cx, async move { remote.agents().await });
        cx.spawn(async move |this, cx| {
            let Ok(listed) = listed.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| match listed {
                Ok(agents) => {
                    this.agents = Rc::new(agents);
                    cx.notify();
                }
                Err(error) => log::info!("cannot list agents: {error:#}"),
            });
        })
        .detach();
    }

    fn onboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let onboarding = cx.new(|_| Onboarding::new(view));
        cx.subscribe_in(
            &onboarding,
            window,
            |this, _, _: &OnboardingEvent, window, cx| {
                this.change(window, cx, |settings| settings.onboarded = true);
                window.close_dialog(cx);
            },
        )
        .detach();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .w(px(560.))
                .p_0()
                .entrance(DialogEntrance::FadeSlide)
                .bg(Palette::new(None).panel)
                .close_button(false)
                .overlay_closable(false)
                .keyboard(false)
                .child(onboarding.clone())
        });
    }

    pub(crate) fn agents(&self) -> Rc<Vec<Agent>> {
        self.agents.clone()
    }

    fn places(&self) -> Vec<Place> {
        self.devices
            .iter()
            .map(|device| Place {
                remote: device.remote.clone(),
                folders: recent_folders(&device.listing),
            })
            .collect()
    }

    fn ensure_compose(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Compose> {
        if let Some(compose) = &self.compose {
            return compose.clone();
        }

        let places = self.places();
        let compose = cx.new(|cx| Compose::new(places, 0, window, cx));
        self.compose_subscription = Some(cx.subscribe_in(
            &compose,
            window,
            |this, compose, event, window, cx| match event {
                ComposeEvent::Back => this.show(Page::Home, cx),
                ComposeEvent::Started(device, entry, text) => {
                    compose.update(cx, |compose, cx| compose.clear(window, cx));
                    this.select(*device, (**entry).clone(), window, cx);
                    if let Page::Chat(chat) = &this.page {
                        chat.update(cx, |chat, cx| chat.queue(text.clone(), cx));
                    }
                    this.refresh(cx);
                }
            },
        ));
        self.compose = Some(compose.clone());

        compose
    }

    fn sync_compose(&self, cx: &mut Context<Self>) {
        if let Some(compose) = self.compose.clone() {
            let places = self.places();
            compose.update(cx, |compose, cx| compose.update_places(places, cx));
        }
    }

    fn new_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.devices.is_empty() {
            return;
        }

        let current = match &self.page {
            Page::Chat(chat) => {
                let (id, ..) = chat.read(cx).key();
                self.devices
                    .iter()
                    .position(|device| device.remote.id.to_string() == id)
                    .unwrap_or(0)
            }
            _ => 0,
        };

        let compose = self.ensure_compose(window, cx);
        compose.update(cx, |compose, cx| {
            compose.prefer(current, cx);
            compose.focus(window, cx);
        });
        if window.viewport_size().width >= px(WIDE) {
            self.show(Page::Home, cx);
        } else {
            self.show(Page::New(compose), cx);
        }
    }

    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut groups = vec![
            CommandGroup::new().label("Actions").items(
                QUICK_ACTIONS
                    .iter()
                    .map(|(icon, label)| CommandItem::new().icon(*icon).label(*label)),
            ),
        ];
        let mut hits: Vec<Vec<(usize, SessionEntry)>> = Vec::new();

        for (index, device) in self.devices.iter().enumerate() {
            let Listing::Ready(sessions) = &device.listing else {
                continue;
            };
            if sessions.is_empty() || !self.visible(index) {
                continue;
            }

            let id = device.remote.id.to_string();
            let items = sessions.iter().map(|entry| {
                let folder = entry.folder();
                let label = entry.label();
                let text = key_text(&(id.clone(), entry.harness.clone(), entry.id.clone()));
                let unread = self.seen.unread(&text, entry.updated_at.as_deref());
                let bright = unread || entry.open || entry.live;
                let entry = entry.clone();
                CommandItem::new()
                    .label(label.clone())
                    .keywords([folder.clone(), device.remote.name.clone()])
                    .child(move |_, cx| {
                        let palette = Palette::of(cx);
                        h_flex()
                            .w_full()
                            .gap_3()
                            .when(!bright, |row| row.text_color(palette.muted))
                            .child(session_icon(&entry, &palette))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .when(unread, |title| title.font_semibold())
                                    .child(SharedString::from(label.clone())),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_sm()
                                    .text_color(palette.muted)
                                    .child(SharedString::from(folder.clone())),
                            )
                            .when(unread, |row| {
                                row.child(
                                    div().flex_none().size_2().rounded_full().bg(palette.unread),
                                )
                            })
                    })
            });
            groups.push(
                CommandGroup::new()
                    .label(device.remote.name.clone())
                    .items(items),
            );
            hits.push(
                sessions
                    .iter()
                    .map(|entry| (index, entry.clone()))
                    .collect(),
            );
        }

        let state = self.search.clone();
        state.update(cx, |state, cx| state.set_query("", window, cx));
        let view = cx.entity().downgrade();
        let hits = Rc::new(hits);

        window.open_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let hits = hits.clone();
            let mut command = Command::new(&state)
                .placeholder("Type an action or a session")
                .bordered(false)
                .max_h(px(420.))
                .on_confirm(move |path, window, cx| {
                    if path.section == 0 {
                        window.close_dialog(cx);
                        let row = path.row;
                        let _ = view.update(cx, |this, cx| this.run_quick(row, window, cx));
                        return;
                    }
                    let Some((device, entry)) = hits
                        .get(path.section - 1)
                        .and_then(|group| group.get(path.row))
                        .cloned()
                    else {
                        return;
                    };
                    window.close_dialog(cx);
                    let _ = view.update(cx, |this, cx| this.select(device, entry, window, cx));
                })
                .on_cancel(|window, cx| window.close_dialog(cx));
            for group in &groups {
                command = command.group(group.clone());
            }

            dialog
                .w(px(560.))
                .p_0()
                .entrance(DialogEntrance::FadeSlide)
                .bg(Palette::new(None).panel)
                .close_button(false)
                .child(command)
        });

        let state = self.search.clone();
        window.defer(cx, move |window, cx| {
            state.update(cx, |state, cx| state.focus(window, cx));
        });
    }

    fn run_quick(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        match row {
            0 => self.new_session(window, cx),
            1 => self.open_finder(window, cx),
            2 => {
                self.section_open = false;
                self.show(Page::Settings(Section::About), cx);
            }
            _ => {
                self.sidebar = !self.sidebar;
                cx.notify();
            }
        }
    }

    fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        self.mark_open(cx);
        let same = match (&self.page, &page) {
            (Page::Settings(_), Page::Settings(_)) | (Page::Search, Page::Search) => true,
            (Page::Chat(from), Page::Chat(to)) => from == to || self.pane_count() > 1,
            _ => false,
        };
        if !same {
            self.serial += 1;
        }
        if let Page::Chat(chat) = &page {
            self.active = Some(chat.entity_id());
        }
        self.page = page;
        cx.notify();
    }

    fn mark_open(&mut self, cx: &Context<Self>) {
        if let Page::Chat(chat) = &self.page {
            self.seen.mark(key_text(&chat.read(cx).key()));
        }
    }

    fn close_session(&mut self, device: usize, entry: SessionEntry, cx: &mut Context<Self>) {
        let Some(remote) = self.devices.get(device).map(|known| known.remote.clone()) else {
            return;
        };

        let key = (
            remote.id.to_string(),
            entry.harness.clone(),
            entry.id.clone(),
        );
        if let Some(Listing::Ready(sessions)) =
            self.devices.get_mut(device).map(|known| &mut known.listing)
        {
            Rc::make_mut(sessions)
                .iter_mut()
                .filter(|known| known.harness == entry.harness && known.id == entry.id)
                .for_each(|known| {
                    known.open = false;
                    known.live = false;
                });
            cx.notify();
        }
        if let Some(chat) = self.pane_of(&key, cx) {
            chat.update(cx, |chat, cx| chat.close(cx));
            return;
        }

        let closed = spawn(cx, async move { remote.close(&entry).await });
        cx.spawn(async move |this, cx| {
            match closed.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => log::warn!("cannot close session: {error:#}"),
                Err(_) => return,
            }
            let _ = this.update(cx, |this, cx| this.refresh(cx));
        })
        .detach();
    }

    // every animation frame re-renders the workspace, and rebuilding thousands of rows costs the frame budget
    fn rows(&self, cx: &Context<Self>) -> Rows {
        let settings = Settings::get(cx);
        let key = RowsKey {
            devices: (self.devices.iter().enumerate())
                .map(|(index, device)| {
                    (
                        device.remote.clone(),
                        self.visible(index),
                        device.listing.clone(),
                    )
                })
                .collect(),
            selected: match &self.page {
                Page::Chat(chat) => Some(chat.read(cx).key()),
                _ => None,
            },
            show: settings.show,
            group: settings.group,
            seen: self.seen.revision(),
            collapsed: self.collapsed.clone(),
            fresh: self.fresh.clone(),
        };

        let mut cache = self.rows.borrow_mut();
        if let Some((known, rows)) = cache.as_ref()
            && *known == key
        {
            return rows.clone();
        }
        let rows = self.build_rows(key.selected.clone(), cx);
        *cache = Some((key, rows.clone()));

        rows
    }

    fn build_rows(&self, selected: Option<(String, String, String)>, cx: &Context<Self>) -> Rows {
        let settings = Settings::get(cx);
        let pinned = self.seen.pinned();
        let session = |index: usize, device: &Device, entry: &SessionEntry| {
            let key = (
                device.remote.id.to_string(),
                entry.harness.clone(),
                entry.id.clone(),
            );
            let text = key_text(&key);
            let selected = selected.as_ref() == Some(&key);
            Row::Session {
                device: index,
                entry: entry.clone(),
                local: device.remote.local.is_some(),
                pinned: pinned.contains(&text),
                selected,
                unread: !selected && self.seen.unread(&text, entry.updated_at.as_deref()),
                fresh: self
                    .fresh
                    .get(&text)
                    .or_else(|| self.fresh.get(&key.0))
                    .copied(),
            }
        };
        let shown = |text: &str, entry: &SessionEntry| match settings.show {
            Show::All => true,
            Show::Active => entry.open || entry.live,
            Show::Unread => self.seen.unread(text, entry.updated_at.as_deref()),
        };

        let mut tops = Vec::new();
        let mut listed = Vec::new();
        for (index, device) in self.devices.iter().enumerate() {
            let Listing::Ready(sessions) = &device.listing else {
                continue;
            };
            if !self.visible(index) {
                continue;
            }
            let id = device.remote.id.to_string();
            for entry in sessions.iter() {
                let text = key_text(&(id.clone(), entry.harness.clone(), entry.id.clone()));
                match pinned.iter().position(|key| *key == text) {
                    Some(at) => tops.push((at, session(index, device, entry))),
                    None if shown(&text, entry) => listed.push((index, device, entry)),
                    None => {}
                }
            }
        }
        tops.sort_by_key(|(at, _)| *at);
        let tops = tops.into_iter().map(|(_, row)| row).collect();

        let mut rows = Vec::new();
        let header = |rows: &mut Vec<Row>, icon: Icon, name: String, link, id: String| {
            let collapsed = self.collapsed.contains(&id);
            rows.push(Row::Group {
                icon: Box::new(icon),
                name: name.into(),
                link,
                id,
                collapsed,
            });
            collapsed
        };

        match settings.group {
            Group::Device => {
                for (index, device) in self.devices.iter().enumerate() {
                    if !self.visible(index) {
                        continue;
                    }
                    let collapsed = header(
                        &mut rows,
                        Icon::new(IconName::Monitor),
                        device.remote.name.clone(),
                        Some(device.remote.link()),
                        device.remote.id.to_string(),
                    );
                    if collapsed {
                        continue;
                    }
                    match &device.listing {
                        Listing::Loading => rows.push(Row::Note("Loading sessions".into())),
                        Listing::Failed(message) => rows.push(Row::Note(message.clone())),
                        Listing::Ready(_) => {
                            let before = rows.len();
                            rows.extend(
                                listed
                                    .iter()
                                    .filter(|(owner, ..)| *owner == index)
                                    .map(|(index, device, entry)| session(*index, device, entry)),
                            );
                            if rows.len() == before {
                                rows.push(Row::Note("No sessions".into()));
                            }
                        }
                    }
                }
            }
            Group::Folder | Group::Harness => {
                listed.sort_by(|a, b| b.2.updated_at.cmp(&a.2.updated_at));
                let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
                for (at, (_, _, entry)) in listed.iter().enumerate() {
                    let name = match settings.group {
                        Group::Folder => entry.folder(),
                        _ => entry.harness.clone(),
                    };
                    match groups.iter_mut().find(|(known, _)| *known == name) {
                        Some((_, members)) => members.push(at),
                        None => groups.push((name, vec![at])),
                    }
                }
                for (name, members) in groups {
                    let (icon, id) = match settings.group {
                        Group::Folder => (Icon::new(IconName::Folder), format!("folder:{name}")),
                        _ => (
                            crate::assets::logo(&name).map_or_else(
                                || Icon::new(IconName::Bot),
                                |path| Icon::empty().path(path),
                            ),
                            format!("harness:{name}"),
                        ),
                    };
                    if header(&mut rows, icon, name, None, id) {
                        continue;
                    }
                    rows.extend(members.into_iter().map(|at| {
                        let (index, device, entry) = listed[at];
                        session(index, device, entry)
                    }));
                }
            }
            Group::None => {
                listed.sort_by(|a, b| b.2.updated_at.cmp(&a.2.updated_at));
                rows.extend(
                    listed
                        .iter()
                        .map(|(index, device, entry)| session(*index, device, entry)),
                );
            }
        }

        if rows.is_empty() {
            let loading = self
                .devices
                .iter()
                .any(|device| matches!(device.listing, Listing::Loading));
            rows.push(Row::Note(
                if loading {
                    "Loading sessions"
                } else {
                    "No sessions"
                }
                .into(),
            ));
        }

        (Rc::new(tops), Rc::new(rows))
    }

    fn toggle_pin(&mut self, device: usize, entry: &SessionEntry, cx: &mut Context<Self>) {
        let Some(known) = self.devices.get(device) else {
            return;
        };

        let key = key_text(&(
            known.remote.id.to_string(),
            entry.harness.clone(),
            entry.id.clone(),
        ));
        self.fresh.insert(key.clone(), Instant::now());
        self.seen.toggle_pin(key);
        cx.notify();
    }

    fn nav(
        &self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        active: bool,
        palette: &Palette,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        h_flex()
            .id(id)
            .gap_2p5()
            .px_2()
            .h_8()
            .relative()
            .rounded_lg()
            .text_sm()
            .text_color(palette.text)
            .hover(|row| row.bg(palette.hover))
            .child(motion::highlight("selection", active, palette.selected))
            .child(Icon::new(icon).size_4().text_color(palette.muted))
            .child(div().flex_1().child(label))
    }

    fn render_sidebar(
        &self,
        full: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::of(cx);
        let (tops, rows) = self.rows(cx);
        let pinned = (!tops.is_empty()).then(|| {
            let view = cx.entity().downgrade();
            v_flex()
                .id("pinned")
                .flex_none()
                .max_h(relative(0.4))
                .overflow_y_scroll()
                .px_2()
                .pb_1()
                .child(
                    h_flex()
                        .h_7()
                        .when(MOBILE, |row| row.h_10())
                        .px_2()
                        .gap_2()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(Icon::new(IconName::Pin).size_3p5())
                        .child("Pinned"),
                )
                .children(
                    tops.iter()
                        .enumerate()
                        .map(|(n, row)| render_row(n, row, &palette, &view, window, cx)),
                )
        });
        let row_palette = Palette::of(cx);
        let view = cx.entity().downgrade();

        let list = uniform_list("sessions", rows.len(), move |range, window, cx| {
            range
                .map(|n| render_row(n, &rows[n], &row_palette, &view, window, cx))
                .collect()
        })
        .track_scroll(&self.list)
        .size_full()
        .px_2()
        .when(full, |list| list.pb_20());
        if let Some(step) = self.smooth.step(window) {
            autoscroll::scroll(&self.list.0.borrow().base_handle, step);
        }
        let list = div()
            .id("sessions-frame")
            .flex_1()
            .min_h_0()
            .relative()
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, event: &gpui_kit::MouseDownEvent, _, cx| {
                    this.autoscroll = Some(Autoscroll::new(event.position));
                    cx.notify();
                }),
            )
            .child(list)
            .child(self.smooth.catcher())
            .vertical_scrollbar(&self.list);

        if full {
            return v_flex()
                .size_full()
                .relative()
                .child(
                    h_flex()
                        .flex_none()
                        .h_16()
                        .pl_4()
                        .pr_2()
                        .items_center()
                        .justify_between()
                        .child(div().text_xl().font_semibold().child("Sessions"))
                        .child(
                            h_flex()
                                .gap_1()
                                .child(self.filter_menu("filter", false, cx))
                                .child(
                                    Button::new("refresh")
                                        .ghost()
                                        .icon(Icon::new(IconName::RefreshCw))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                                )
                                .child(
                                    Button::new("settings")
                                        .ghost()
                                        .icon(Icon::new(IconName::Settings))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.section_open = false;
                                            this.show(Page::Settings(Section::About), cx);
                                        })),
                                ),
                        ),
                )
                .children(pinned.map(|pinned| pinned.pt_2()))
                .child(
                    h_flex()
                        .id("search")
                        .flex_none()
                        .mx_4()
                        .mb_2()
                        .h_10()
                        .px_3()
                        .gap_2()
                        .rounded_xl()
                        .border_1()
                        .border_color(palette.border)
                        .bg(palette.raised)
                        .text_color(palette.muted)
                        .child(Icon::new(IconName::Search).size_4())
                        .child("Search sessions")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx))),
                )
                .child(list)
                .child(
                    div().absolute().bottom_4().right_4().child(
                        Button::new("new")
                            .primary()
                            .large()
                            .h_12()
                            .px_5()
                            .rounded_full()
                            .shadow_lg()
                            .icon(Icon::new(IconName::SquarePen))
                            .label("New session")
                            .cursor_pointer()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.new_session(window, cx)),
                            ),
                    ),
                )
                .into_any_element();
        }

        let shortcut = |keys: &'static str| {
            div()
                .flex_none()
                .when(MOBILE, |key| key.hidden())
                .text_xs()
                .text_color(palette.muted)
                .child(keys)
        };

        v_flex()
            .h_full()
            .w(px(self.sidebar_width))
            .flex_none()
            .child(
                v_flex()
                    .px_2()
                    .child(
                        self.nav(
                            "new",
                            IconName::SquarePen,
                            "New session",
                            matches!(self.page, Page::New(_) | Page::Home),
                            &palette,
                        )
                        .child(shortcut("Ctrl N"))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.new_session(window, cx))),
                    )
                    .child(
                        self.nav(
                            "search",
                            IconName::Search,
                            "Search",
                            matches!(self.page, Page::Search),
                            &palette,
                        )
                        .child(shortcut("Ctrl Shift F"))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.open_finder(window, cx))),
                    ),
            )
            .children(pinned.map(|pinned| pinned.pt_3()))
            .child(
                h_flex()
                    .px_4()
                    .pt_3()
                    .pb_1()
                    .justify_between()
                    .items_center()
                    .child(div().text_xs().text_color(palette.muted).child("Sessions"))
                    .child(
                        h_flex()
                            .gap_0p5()
                            .child(self.filter_menu("filter", true, cx))
                            .child(
                                Button::new("refresh")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::RefreshCw))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                            ),
                    ),
            )
            .child(list)
            .child(self.render_footer(cx))
            .into_any_element()
    }

    fn render_agents(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.agents.is_empty() || self.remote.is_none() {
            return None;
        }

        let palette = Palette::of(cx);
        let shown = self
            .agents
            .iter()
            .take(STACK)
            .enumerate()
            .map(|(n, agent)| {
                let summary = SharedString::from(agents::summary(agent));
                div()
                    .id(("stack", n))
                    .when(n > 0, |avatar| avatar.ml(px(-6.)))
                    .rounded_full()
                    .border_2()
                    .border_color(palette.window)
                    .child(agents::avatar(&agent.harness, rems(1.25), &palette))
                    .tooltip(move |window, cx| Tooltip::new(summary.clone()).build(window, cx))
            });
        let more = self.agents.len().saturating_sub(STACK);
        let account = self.agents.iter().find(|agent| agent.plan.is_some());
        let label = account.and_then(|agent| {
            let plan = agent.plan.clone()?;
            let summary = SharedString::from(agents::summary(agent));
            Some(
                div()
                    .id("stack-plan")
                    .ml_1()
                    .child(agents::plan(plan, &palette, cx))
                    .tooltip(move |window, cx| Tooltip::new(summary.clone()).build(window, cx)),
            )
        });
        let list = self.agents.clone();

        Some(
            div()
                .occlude()
                .pr_2()
                .child(
                    Popover::new("agents")
                        .anchor(Anchor::TopRight)
                        .trigger(
                            Button::new("agents-trigger")
                                .ghost()
                                .small()
                                .cursor_pointer()
                                .child(h_flex().items_center().children(shown).when(
                                    more > 0,
                                    |row| {
                                        row.child(
                                            div()
                                                .ml_1()
                                                .text_xs()
                                                .text_color(palette.muted)
                                                .child(SharedString::from(format!("+{more}"))),
                                        )
                                    },
                                ))
                                .children(label),
                        )
                        .content(move |_, _, cx| {
                            let palette = Palette::of(cx);
                            v_flex()
                                .id("agents-list")
                                .w(px(340.))
                                .max_h(px(520.))
                                .overflow_y_scroll()
                                .gap_2()
                                .child(
                                    div()
                                        .px_1()
                                        .text_sm()
                                        .font_semibold()
                                        .child("Agents on this device"),
                                )
                                .children(
                                    list.iter().map(|agent| agents::card(agent, &palette, cx)),
                                )
                        }),
                )
                .into_any_element(),
        )
    }

    fn render_upgrade(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let accent = cx.theme().primary;
        let palette = Palette::of(cx);
        let (text, clickable, tooltip) = match &self.upgrade {
            Upgrade::Current => return None,
            Upgrade::Ready(version) => (
                SharedString::from(format!("Update to {version}")),
                true,
                Some(SharedString::from("Install the update and restart Atrix")),
            ),
            Upgrade::Installing => (SharedString::from("Installing update"), false, None),
            Upgrade::Failed(error) => (
                SharedString::from("Update failed. Retry"),
                true,
                Some(error.clone()),
            ),
        };
        let installing = matches!(self.upgrade, Upgrade::Installing);

        Some(
            motion::rise(
                h_flex()
                    .id("upgrade")
                    .gap_2()
                    .px_3()
                    .h_8()
                    .rounded_lg()
                    .bg(accent.opacity(0.16))
                    .text_sm()
                    .text_color(accent.blend(palette.text.opacity(0.45)))
                    .child(Icon::new(IconName::ArrowDown).size_3p5())
                    .child(if installing {
                        ShimmerText::new(text).into_any_element()
                    } else {
                        div().child(text).into_any_element()
                    })
                    .when(clickable, |banner| {
                        banner
                            .cursor_pointer()
                            .hover(|banner| banner.bg(accent.opacity(0.24)))
                            .on_click(cx.listener(|this, _, _, cx| this.install_update(cx)))
                    })
                    .when_some(tooltip, |banner, tooltip| {
                        banner.tooltip(move |window, cx| {
                            Tooltip::new(tooltip.clone()).build(window, cx)
                        })
                    }),
                "upgrade-banner",
            )
            .into_any_element(),
        )
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let accent = cx.theme().primary;
        let name = self
            .devices
            .first()
            .map(|device| device.remote.name.clone())
            .unwrap_or_default();
        let initial = name
            .chars()
            .find(|c| c.is_alphanumeric())
            .map_or('?', |c| c.to_ascii_uppercase())
            .to_string();
        let settings = matches!(self.page, Page::Settings(_));

        v_flex()
            .flex_none()
            .px_2()
            .pb_2()
            .pt_1()
            .gap_2()
            .children(self.render_upgrade(cx))
            .child(
                h_flex()
                    .id("device")
                    .gap_2p5()
                    .px_2()
                    .h_9()
                    .relative()
                    .rounded_lg()
                    .hover(|row| row.bg(palette.hover))
                    .child(motion::highlight("selection", settings, palette.selected))
                    .child(
                        div()
                            .flex_none()
                            .size_6()
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(accent.opacity(0.85))
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().primary_foreground)
                            .child(SharedString::from(initial)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .child(SharedString::from(name)),
                    )
                    .child(
                        Icon::new(IconName::Settings)
                            .size_4()
                            .text_color(palette.muted),
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.section_open = false;
                        this.show(Page::Settings(Section::About), cx);
                    })),
            )
    }

    fn install_update(&mut self, cx: &mut Context<Self>) {
        if matches!(self.upgrade, Upgrade::Installing | Upgrade::Current) {
            return;
        }

        self.upgrade = Upgrade::Installing;
        cx.notify();
        let installed = spawn(cx, async {
            tokio::task::spawn_blocking(update::install).await
        });
        cx.spawn(async move |this, cx| {
            let error = match installed.await {
                Ok(Ok(Err(error))) => format!("{error:#}"),
                _ => "The update stopped unexpectedly.".to_owned(),
            };
            log::warn!("cannot update: {error}");
            let _ = this.update(cx, |this, cx| {
                this.upgrade = Upgrade::Failed(error.into());
                cx.notify();
            });
        })
        .detach();
    }

    fn filter_menu(
        &self,
        id: &'static str,
        small: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let settings = Settings::get(cx);
        let (show, group) = (settings.show, settings.group);
        let view = cx.entity().downgrade();

        Button::new(id)
            .ghost()
            .when(small, |button| button.xsmall())
            .icon(Icon::new(IconName::ListFilter))
            .selected(show != Show::All || group != Group::Device)
            .tooltip("Filter and group")
            .cursor_pointer()
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let set = |label: &'static str, checked: bool, edit: fn(&mut Settings)| {
                    let view = view.clone();
                    PopupMenuItem::new(label)
                        .checked(checked)
                        .on_click(move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| this.change(window, cx, edit));
                        })
                };

                menu.label("Show")
                    .item(set("All sessions", show == Show::All, |s| {
                        s.show = Show::All
                    }))
                    .item(set("Active only", show == Show::Active, |s| {
                        s.show = Show::Active
                    }))
                    .item(set("Unread only", show == Show::Unread, |s| {
                        s.show = Show::Unread
                    }))
                    .separator()
                    .label("Group by")
                    .item(set("Device", group == Group::Device, |s| {
                        s.group = Group::Device
                    }))
                    .item(set("Folder", group == Group::Folder, |s| {
                        s.group = Group::Folder
                    }))
                    .item(set("Harness", group == Group::Harness, |s| {
                        s.group = Group::Harness
                    }))
                    .item(set("None", group == Group::None, |s| s.group = Group::None))
            })
    }

    fn render_setup(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let scanner = cx.has_global::<Scanner>();
        let step = |n: &'static str, text: &'static str| {
            h_flex()
                .gap_3()
                .items_center()
                .child(
                    div()
                        .flex_none()
                        .size_6()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(palette.raised)
                        .text_xs()
                        .text_color(palette.muted)
                        .child(n),
                )
                .child(div().text_sm().child(text))
        };

        v_flex()
            .size_full()
            .px_6()
            .py_8()
            .gap_6()
            .bg(palette.panel)
            .child(motion::rise(
                v_flex()
                    .flex_1()
                    .justify_center()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .size_16()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_2xl()
                            .border_1()
                            .border_color(palette.border)
                            .bg(palette.raised)
                            .child(Icon::new(IconName::MonitorSmartphone).size_8()),
                    )
                    .child(
                        div()
                            .text_xl()
                            .font_semibold()
                            .child("Connect to your desktop"),
                    )
                    .child(
                        v_flex()
                            .gap_3()
                            .pt_2()
                            .child(step("1", "Open Atrix on your desktop."))
                            .child(step("2", "Go to Settings, then Sync."))
                            .child(step(
                                "3",
                                if scanner {
                                    "Scan the QR code shown there."
                                } else {
                                    "Copy the device link and paste it below."
                                },
                            )),
                    ),
                "setup-intro",
            ))
            .child(
                v_flex()
                    .flex_none()
                    .gap_3()
                    .when(scanner, |column| {
                        column
                            .child(
                                Button::new("scan")
                                    .primary()
                                    .large()
                                    .h_12()
                                    .icon(Icon::new(IconName::ScanQrCode))
                                    .label("Scan QR code")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.scan(true, window, cx)
                                    })),
                            )
                            .child(
                                h_flex()
                                    .gap_3()
                                    .items_center()
                                    .child(div().flex_1().h(px(1.)).bg(palette.border))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(palette.muted)
                                            .child("or paste the device link"),
                                    )
                                    .child(div().flex_1().h(px(1.)).bg(palette.border)),
                            )
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                menu::editable(&self.link)
                                    .flex_1()
                                    .child(Input::new(&self.link).large()),
                            )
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
                    .children(self.setup_note.clone().map(|message| {
                        motion::rise(
                            div()
                                .text_sm()
                                .text_color(palette.danger)
                                .child(message.clone()),
                            SharedString::from(format!("setup-note/{message}")),
                        )
                    })),
            )
    }

    fn render_page(&self, back: bool, cx: &mut Context<Self>) -> AnyElement {
        match &self.page {
            Page::Chat(chat) => {
                chat.update(cx, |chat, cx| chat.set_back(back, cx));
                chat.clone()
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element()
            }
            Page::New(compose) => {
                compose.update(cx, |compose, _| compose.set_back(back));
                compose.clone().into_any_element()
            }
            Page::Settings(section) => self.render_settings(*section, back, cx).into_any_element(),
            Page::Search => self.render_finder(cx),
            Page::Home if let Some(compose) = self.compose.clone() => {
                compose.update(cx, |compose, _| compose.set_back(false));
                compose.into_any_element()
            }
            Page::Home => {
                let palette = Palette::of(cx);
                v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap_4()
                    .child(
                        div()
                            .size_12()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_2xl()
                            .border_1()
                            .border_color(palette.border)
                            .bg(palette.raised)
                            .child(
                                Icon::new(IconName::MessageSquare)
                                    .size_5()
                                    .text_color(palette.muted),
                            ),
                    )
                    .child(
                        v_flex()
                            .items_center()
                            .gap_1()
                            .child(div().font_semibold().child("No session open"))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(palette.muted)
                                    .child("Select a session or start a new one."),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("home-new")
                                    .small()
                                    .primary()
                                    .icon(Icon::new(IconName::SquarePen))
                                    .label("New session")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.new_session(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("home-search")
                                    .small()
                                    .outline()
                                    .icon(Icon::new(IconName::Search))
                                    .label("Search")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_search(window, cx)
                                    })),
                            ),
                    )
                    .into_any_element()
            }
        }
    }
}

fn render_row(
    n: usize,
    row: &Row,
    palette: &Palette,
    view: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> AnyElement {
    let compact = Settings::get(cx).compact && !MOBILE;
    let gap = if compact { px(1.) } else { px(2.) };

    div()
        .w_full()
        .py(gap)
        .child(row_content(n, row, compact, palette, view, window, cx))
        .into_any_element()
}

fn row_content(
    n: usize,
    row: &Row,
    compact: bool,
    palette: &Palette,
    view: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> AnyElement {
    match row {
        Row::Group {
            icon,
            name,
            link,
            id,
            collapsed,
        } => {
            let link = link.clone();
            let toggled = id.clone();
            let view = view.clone();
            h_flex()
                .id(("row", n))
                .w_full()
                .h_7()
                .when(compact, |row| row.h_6())
                .when(MOBILE, |row| row.h_12())
                .px_2()
                .gap_2()
                .rounded_lg()
                .text_xs()
                .text_color(palette.muted)
                .hover(|row| row.text_color(palette.text))
                .child((**icon).clone().size_3p5())
                .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                .child(motion::chevron(
                    SharedString::from(format!("chevron/{id}")),
                    !*collapsed,
                ))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    let toggled = toggled.clone();
                    let _ = view.update(cx, |this, cx| {
                        if this.collapsed.remove(&toggled) {
                            this.fresh.insert(toggled.clone(), Instant::now());
                        } else {
                            this.collapsed.insert(toggled);
                        }
                        cx.notify();
                    });
                })
                .context_menu(move |popup, _, _| match &link {
                    Some(link) => {
                        popup.item(menu::copy("Copy device link", IconName::Link, link.clone()))
                    }
                    None => popup,
                })
                .into_any_element()
        }
        Row::Note(text) => h_flex()
            .id(("row", n))
            .w_full()
            .h_8()
            .when(compact, |row| row.h_7())
            .when(MOBILE, |row| row.h_12().gap_3().text_base())
            .px_2()
            .text_sm()
            .text_color(palette.muted)
            .child(div().min_w_0().truncate().child(text.clone()))
            .into_any_element(),
        Row::Session {
            device,
            entry,
            local,
            pinned,
            selected,
            unread,
            fresh,
        } => {
            let picked = entry.clone();
            let key = SharedString::from(format!("pick/{}/{}", entry.harness, entry.id));
            let device = *device;
            let local = *local;
            let pinned = *pinned;
            let click_view = view.clone();
            let menu_view = view.clone();
            let menu_entry = entry.clone();
            let bright = *selected || *unread;
            let row = h_flex()
                .id(("row", n))
                .w_full()
                .gap_2p5()
                .px_2()
                .h_8()
                .when(compact, |row| row.h_7())
                .when(MOBILE, |row| row.h_12().gap_3().text_base())
                .rounded_lg()
                .text_sm()
                .text_color(if bright { palette.text } else { palette.muted })
                .hover(|row| row.bg(palette.hover).text_color(palette.text))
                .child(motion::highlight(key, *selected, palette.selected))
                .child(session_icon(entry, palette))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(*unread, |title| title.font_semibold())
                        .child(SharedString::from(entry.label())),
                )
                .when(*unread, |row| {
                    row.child(div().flex_none().size_2().rounded_full().bg(palette.unread))
                })
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    let picked = picked.clone();
                    let _ =
                        click_view.update(cx, |this, cx| this.select(device, picked, window, cx));
                });
            let row = row.when(!MOBILE, |row| {
                row.on_drag(
                    DraggedSession {
                        device,
                        entry: entry.clone(),
                    },
                    |drag, _, _, cx| cx.new(|_| drag.clone()),
                )
            });
            let row = match motion::young(*fresh) {
                Some(delta) => motion::settle(row, delta, window, cx),
                None => row,
            };

            row.context_menu(move |popup, _, _| {
                session_menu(popup, device, local, pinned, &menu_entry, &menu_view)
            })
            .into_any_element()
        }
    }
}

fn recent_folders(listing: &Listing) -> Vec<String> {
    let Listing::Ready(sessions) = listing else {
        return Vec::new();
    };
    let mut folders: Vec<String> = Vec::new();

    for entry in sessions.iter() {
        let folder = entry.cwd.display().to_string();
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }

    folders
}

fn key_text((device, harness, id): &(String, String, String)) -> String {
    format!("{device}/{harness}/{id}")
}

fn session_menu(
    popup: PopupMenu,
    device: usize,
    local: bool,
    pinned: bool,
    entry: &SessionEntry,
    view: &WeakEntity<Workspace>,
) -> PopupMenu {
    let folder = entry.cwd.clone();
    let pin_view = view.clone();
    let pin_entry = entry.clone();
    let popup = popup
        .item(
            PopupMenuItem::new(if pinned { "Unpin" } else { "Pin" })
                .icon(if pinned {
                    IconName::PinOff
                } else {
                    IconName::Pin
                })
                .on_click(move |_, _, cx| {
                    let _ = pin_view.update(cx, |this, cx| this.toggle_pin(device, &pin_entry, cx));
                }),
        )
        .when(local, |popup| {
            popup.item(
                PopupMenuItem::new("Open folder")
                    .icon(IconName::FolderOpen)
                    .on_click(move |_, _, cx| cx.open_with_system(&folder)),
            )
        })
        .item(menu::copy(
            "Copy folder path",
            IconName::Copy,
            entry.cwd.display().to_string(),
        ))
        .item(menu::copy(
            "Copy session ID",
            IconName::Hash,
            entry.id.clone(),
        ));

    if !entry.open {
        return popup;
    }

    let view = view.clone();
    let entry = entry.clone();
    popup.separator().item(
        PopupMenuItem::element(|_, _| {
            let danger = Palette::new(None).danger;
            h_flex()
                .gap_2()
                .text_color(danger)
                .child(Icon::new(IconName::Power).size_4().text_color(danger))
                .child("Close session")
        })
        .on_click(move |_, _, cx| {
            let entry = entry.clone();
            let _ = view.update(cx, |this, cx| this.close_session(device, entry, cx));
        }),
    )
}

pub fn header(title: impl IntoElement) -> gpui_kit::Div {
    h_flex()
        .flex_none()
        .h_12()
        .px_5()
        .gap_2()
        .items_center()
        .child(title)
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let grain = Settings::get(cx).grain().filter(|grain| *grain > 0.);

        self.compose(window, cx)
            .relative()
            .children(grain.map(|grain| {
                img(noise())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .opacity(grain * 0.35)
            }))
    }
}

fn noise() -> Arc<Image> {
    static NOISE: OnceLock<Arc<Image>> = OnceLock::new();

    NOISE
        .get_or_init(|| {
            Arc::new(Image::from_bytes(
                ImageFormat::Svg,
                br#"<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="1600"><filter id="grain"><feTurbulence type="fractalNoise" baseFrequency="0.85" numOctaves="3" stitchTiles="stitch"/><feColorMatrix type="saturate" values="0"/></filter><rect width="100%" height="100%" filter="url(#grain)"/></svg>"#
                    .to_vec(),
            ))
        })
        .clone()
}

impl Workspace {
    fn compose(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui_kit::Div {
        let palette = Palette::of(cx);
        let mobile = MOBILE;
        let wide = window.viewport_size().width >= px(WIDE);
        let safe_area = cx
            .try_global::<crate::SafeArea>()
            .map_or_else(|| window.insets().safe_area, |area| (area.0)());

        let root = v_flex()
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &SearchSessions, window, cx| this.open_search(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &FindSessions, window, cx| this.open_finder(window, cx)),
            )
            .on_action(cx.listener(|this, _: &NewSession, window, cx| this.new_session(window, cx)))
            .size_full()
            .pt(safe_area.top)
            .pr(safe_area.right)
            .pb(safe_area.bottom)
            .pl(safe_area.left)
            .bg(palette.window)
            .text_color(palette.text);

        let root = if mobile {
            root.on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key != "escape" || this.remote.is_none() {
                    return;
                }
                match this.page {
                    Page::Home => return,
                    Page::Settings(_) if this.section_open => {
                        this.section_open = false;
                        this.serial += 1;
                        cx.notify();
                    }
                    _ => this.show(Page::Home, cx),
                }
                cx.stop_propagation();
            }))
        } else {
            root.child(
                TitleBar::new()
                    .child(
                        h_flex().pl_1().child(
                            div().occlude().child(
                                Button::new("toggle-sidebar")
                                    .ghost()
                                    .small()
                                    .icon(Icon::new(IconName::PanelLeft))
                                    .cursor_pointer()
                                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                        this.hover_toggle(*hovered, cx);
                                    }))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sidebar = !this.sidebar;
                                        this.peek = false;
                                        cx.notify();
                                    })),
                            ),
                        ),
                    )
                    .children(self.render_agents(cx)),
            )
        };

        let overlay = match self.autoscroll.as_mut() {
            Some(state) => {
                let delta = state.step(window.mouse_position());
                autoscroll::scroll(&self.list.0.borrow().base_handle, delta);
                window.request_animation_frame();
                Some(state.render(
                    cx.entity().downgrade(),
                    |this| &mut this.autoscroll,
                    &palette,
                ))
            }
            None => None,
        };
        let root = root.children(overlay);

        if self.remote.is_none() {
            return root.child(self.render_setup(cx));
        }
        if self.compose.is_none() && !self.devices.is_empty() {
            self.ensure_compose(window, cx);
        }

        if !wide {
            let body = match self.page {
                Page::Home => div()
                    .size_full()
                    .bg(palette.panel)
                    .child(self.render_sidebar(true, window, cx))
                    .into_any_element(),
                _ => div()
                    .size_full()
                    .bg(palette.panel)
                    .child(self.render_page(true, cx))
                    .into_any_element(),
            };
            return root.child(motion::rise(
                div().flex_1().min_h_0().child(body),
                ("page", self.serial),
            ));
        }

        let page = match &self.page {
            Page::Chat(_) if self.pane_count() > 1 => self.render_panes(cx),
            Page::Chat(chat) => {
                let target = Some(chat.entity_id());
                let page = self.render_page(false, cx);
                self.drop_target(target, page, cx).into_any_element()
            }
            _ => {
                let page = self.render_page(false, cx);
                self.drop_target(None, page, cx).into_any_element()
            }
        };
        let sidebar = self.render_sidebar(false, window, cx);
        let width = self.sidebar_width;
        let (sidebar, peek) = if !self.sidebar && self.peek {
            let peek = div()
                .id("peek")
                .occlude()
                .absolute()
                .top_0()
                .left_1p5()
                .bottom_1p5()
                .w(px(width))
                .rounded_xl()
                .border_1()
                .border_color(palette.border)
                .bg(palette.panel)
                .shadow_lg()
                .overflow_hidden()
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.peek_inside = *hovered;
                    if !*hovered {
                        this.peek = false;
                    }
                    cx.notify();
                }))
                .child(sidebar);

            (None, Some(motion::fade(peek, "peek")))
        } else {
            (Some(sidebar), None)
        };
        let edge = self.sidebar.then(|| {
            gpui_kit::base::resize_handle::<SidebarEdge, SidebarEdge>(
                "sidebar-edge",
                Axis::Horizontal,
            )
            .with_appearance(Rc::new(|_, _, _| Some(div().into_any_element())))
            .inside(HandleEdge::Trailing)
            .on_drag(SidebarEdge, |edge, _, _, cx| cx.new(|_| edge.clone()))
        });

        root.on_drag_move(
            cx.listener(|this, event: &DragMoveEvent<SidebarEdge>, _, cx| {
                let (min, max) = SIDEBAR_RANGE;
                this.sidebar_width = f32::from(event.event.position.x).clamp(min, max);
                cx.notify();
            }),
        )
        .on_drop(cx.listener(|this, _: &SidebarEdge, window, cx| {
            let width = this.sidebar_width;
            this.change(window, cx, |settings| settings.sidebar = width);
        }))
        .child(
            h_flex()
                .flex_1()
                .min_h_0()
                .relative()
                .child(
                    div()
                        .flex_none()
                        .h_full()
                        .relative()
                        .overflow_hidden()
                        .children(sidebar)
                        .children(edge)
                        .with_spring(
                            "sidebar",
                            motion::spring(self.sidebar),
                            move |cell, phase| {
                                let open = phase.0.clamp(0., 1.);
                                cell.w(px(6. + (width - 6.) * open)).opacity(open)
                            },
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .pr_1p5()
                        .pb_1p5()
                        .child(motion::fade(
                            div()
                                .size_full()
                                .rounded_xl()
                                .border_1()
                                .border_color(palette.border)
                                .bg(palette.panel)
                                .shadow_lg()
                                .overflow_hidden()
                                .child(motion::rise(
                                    div().size_full().child(page),
                                    ("page", self.serial),
                                )),
                            "panel",
                        )),
                )
                .children(peek),
        )
    }

    fn hover_toggle(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.sidebar {
            return;
        }
        if hovered {
            self.peek = true;
            cx.notify();
            return;
        }

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PEEK_GRACE).await;
            let _ = this.update(cx, |this, cx| {
                if !this.peek_inside {
                    this.peek = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

fn scale_slider(scale: f32) -> SliderState {
    SliderState::new()
        .min(MIN_SCALE * 100.)
        .max(MAX_SCALE * 100.)
        .step(5.)
        .default_value(scale * 100.)
}

fn session_icon(entry: &SessionEntry, palette: &Palette) -> gpui_kit::Div {
    let running = entry.open || entry.live;

    div()
        .flex_none()
        .relative()
        .child(badge(&entry.folder(), &entry.harness).when(!running, |badge| badge.opacity(0.35)))
        .when(running, |cell| {
            cell.child(
                div()
                    .absolute()
                    .bottom_neg_0p5()
                    .right_neg_0p5()
                    .size_2()
                    .rounded_full()
                    .border_1()
                    .border_color(palette.window)
                    .bg(palette.live),
            )
        })
}
