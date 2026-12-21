mod agent_config;
mod channels;
mod commands;
mod devices;
mod finder;
mod general;
mod instructions;
mod keys;
mod mcp_settings;
mod outdated;
mod pairing;
mod panes;
mod pip;
mod preferences;
mod privacy;
mod profile;
mod profiles;
mod rail;
mod recognition;
mod release;
mod sessions;
mod shelf;
mod side;
mod sidebar;
mod skills;
mod tabs;
mod titlebar;
mod upgrade;
mod voice;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::mem::discriminant;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use atrix_client::{Agent, Member, Remote};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::color_picker::{ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::resizable::HandleEdge;
use gpui_kit::component::slider::{SliderEvent, SliderState, SliderValue};
use gpui_kit::component::{
    ActiveTheme, Colorize, Icon, InteractiveElementExt, Sizable, StyledExt, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, AnyElement, App, Axis, Context, DragMoveEvent, Entity, EntityId, FocusHandle,
    Hsla, Image, ImageFormat, ObjectFit, SharedString, StyleRefinement, Subscription, Task,
    UniformListScrollHandle, Window, div, img, px, rems,
};

use self::commands::Commands;
use self::devices::Device;
use self::finder::Finder;
use self::panes::{Closing, Pane, SIDEBAR_RANGE, SidebarEdge, Zone};
use self::sessions::{Rows, RowsKey, key_text};
use self::upgrade::{Check, Upgrade};
use crate::autoscroll::{self, Autoscroll};
use crate::chat::Chat;
use crate::compose::{Compose, ComposeEvent};
use crate::knowledge::Knowledge;
use crate::seen::Seen;
use crate::settings::{MAX_SCALE, MIN_SCALE, Settings};
use crate::style::Palette;
use crate::{
    FindSessions, NewSession, Profile, SearchSessions, chrome, menu, motion, shade, spawn,
};

pub(crate) use commands::searching;
pub(crate) use preferences::ACCENTS;
pub use preferences::Section;

const WIDE: f32 = 760.;

pub(crate) use crate::touch::MOBILE;

const POLL: Duration = Duration::from_secs(20);

const AGENTS_CHECK: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, PartialEq)]
enum Page {
    Home,
    Chat(Entity<Chat>),
    New(Entity<Compose>),
    Settings(Section),
    Search,
    Channel(String),
    Knowledge(Entity<Knowledge>),
    Inbox,
}

pub struct Workspace {
    remote: Option<Remote>,
    devices: Vec<Device>,
    page: Page,
    panes: Vec<Vec<Pane>>,
    tabs: Vec<Entity<Chat>>,
    preview: Option<EntityId>,
    tab_moved: Option<(EntityId, std::time::Instant)>,
    active: Option<EntityId>,
    drop_zone: Option<(Option<EntityId>, Zone)>,
    sidebar: bool,
    peek: bool,
    peek_inside: bool,
    finder: Finder,
    sidebar_width: f32,
    focus: FocusHandle,
    commands: Commands,
    link: Entity<InputState>,
    device_link: Entity<InputState>,
    list: UniformListScrollHandle,
    pairing_note: Option<SharedString>,
    adding_device: bool,
    setup_note: Option<devices::SetupNote>,
    setup_manual: bool,
    section_open: bool,
    settings_filter: Entity<InputState>,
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
    rows: RefCell<Option<(RowsKey, Rows)>>,
    closing: Vec<Closing>,
    autoscroll: Option<Autoscroll>,
    upgrade: Option<Upgrade>,
    check: Check,
    reset_armed: Option<Task<()>>,
    voice: voice::Voice,
    compose: Option<Entity<Compose>>,
    compose_subscription: Option<Subscription>,
    agents: Rc<Vec<Agent>>,
    agent_config: Option<Entity<agent_config::AgentConfig>>,
    upkeep: HashMap<String, outdated::Upkeep>,
    chatting: bool,
    channels: channels::Channels,
    knowledge: Option<Entity<Knowledge>>,
    sides: Vec<Entity<side::Side>>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(remote: Option<Remote>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (commands, commanding) = Commands::new(window, cx);
        let link = cx.new(|cx| menu::field("atrix://...", window, cx));
        let device_link = cx.new(|cx| menu::field("atrix://...", window, cx));
        let settings_filter = cx.new(|cx| menu::field("Search", window, cx));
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
        let shown = settings.accent().unwrap_or(cx.theme().primary);
        let accent = cx.new(|cx| ColorPickerState::new(window, cx).default_value(shown));
        let (finder, finding) = Finder::new(window, cx);
        let subscriptions = vec![
            finding,
            commanding,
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
            cx.subscribe_in(
                &ui_scale,
                window,
                |this, _, event, window, cx| match *event {
                    SliderEvent::Release(SliderValue::Single(value)) => {
                        this.change(window, cx, |settings| settings.ui_scale = value / 100.);
                    }
                    _ => cx.notify(),
                },
            ),
            cx.subscribe_in(
                &text_scale,
                window,
                |this, _, event, window, cx| match *event {
                    SliderEvent::Release(SliderValue::Single(value)) => {
                        this.change(window, cx, |settings| settings.text_scale = value / 100.);
                    }
                    _ => cx.notify(),
                },
            ),
            cx.subscribe_in(&accent, window, |this, _, event, window, cx| {
                let ColorPickerEvent::Change(color) = event;
                let hex = color.map(|color| color.to_hex());
                this.change(window, cx, |settings| settings.accent = hex);
            }),
            cx.observe_global_in::<Settings>(window, |this, window, cx| {
                this.sync_agent_inbox(cx);
                let effective = Settings::get(cx).accent().unwrap_or(cx.theme().primary);
                let shown = this.accent.read(cx).value().map(|color| color.to_hex());
                if shown == Some(effective.to_hex()) {
                    return;
                }

                this.accent
                    .update(cx, |state, cx| state.set_value(effective, window, cx));
            }),
            cx.observe_global::<crate::inbox::Inbox>(|_, cx| cx.notify()),
            cx.observe_global::<crate::privacy::Sharing>(|_, cx| cx.notify()),
            cx.observe_global_in::<crate::mention::Sessions>(window, |this, window, cx| {
                this.follow_mention(window, cx);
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
            cx.subscribe(&settings_filter, |this, _, event, cx| {
                if let InputEvent::Change = event {
                    this.follow_filter(cx);
                    cx.notify();
                }
            }),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);

        let mut workspace = Self {
            remote,
            devices: Vec::new(),
            page: Page::Home,
            panes: Vec::new(),
            tabs: Vec::new(),
            preview: None,
            tab_moved: None,
            active: None,
            drop_zone: None,
            sidebar: true,
            peek: false,
            peek_inside: false,
            finder,
            sidebar_width: settings.sidebar,
            focus,
            commands,
            link,
            device_link,
            list: UniformListScrollHandle::new(),
            pairing_note: None,
            adding_device: false,
            setup_note: None,
            setup_manual: false,
            section_open: false,
            settings_filter,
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
            rows: RefCell::new(None),
            closing: Vec::new(),
            autoscroll: None,
            upgrade: None,
            check: Check::Idle,
            reset_armed: None,
            voice: voice::Voice::new(cx.global::<Profile>().data_dir.as_deref()),
            compose: None,
            compose_subscription: None,
            agents: Rc::new(Vec::new()),
            agent_config: None,
            upkeep: HashMap::new(),
            chatting: false,
            channels: channels::Channels::load(cx),
            knowledge: None,
            sides: Vec::new(),
            _subscriptions: subscriptions,
        };
        workspace.refresh(cx);
        workspace.watch_channels(window, cx);
        cx.spawn(async move |this, cx| {
            loop {
                if this.update(cx, |this, cx| this.load_agents(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(AGENTS_CHECK).await;
            }
        })
        .detach();
        Self::check_updates(cx);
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

    fn reset_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.sidebar_width;
        let target = Settings::default().sidebar;
        let reduce = cx.reduce_motion();

        let this = cx.entity().downgrade();
        motion::tween(
            window,
            Instant::now(),
            motion::ENTER,
            reduce,
            move |eased, window, cx| {
                this.update(cx, |this, cx| {
                    this.sidebar_width = from + (target - from) * eased;
                    if eased >= 1. {
                        this.change(window, cx, |settings| settings.sidebar = target);
                    }
                    cx.notify();
                })
                .is_ok()
            },
        );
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
                    this.upkeep
                        .retain(|_, upkeep| *upkeep != outdated::Upkeep::Failed);
                    this.sync_agent_inbox(cx);
                    cx.notify();
                }
                Err(error) => log::info!("cannot list agents: {error:#}"),
            });
        })
        .detach();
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
                ComposeEvent::Call => {
                    if let Page::Chat(chat) = &this.page {
                        chat.update(cx, |chat, cx| chat.start_call(cx));
                    }
                }
                ComposeEvent::Started(device, entry, text, mentions) => {
                    let top = compose.read(cx).card_top();
                    compose.update(cx, |compose, cx| compose.clear(window, cx));
                    this.select(*device, (**entry).clone(), window, cx);
                    if let Page::Chat(chat) = &this.page {
                        chat.update(cx, |chat, cx| {
                            if let Some(top) = top {
                                chat.launch(top, cx);
                            }
                            chat.queue(text.clone(), mentions.clone(), cx)
                        });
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

    fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        self.mark_open(cx);
        if let Page::Knowledge(knowledge) = &self.page
            && !matches!(page, Page::Knowledge(_))
        {
            knowledge.update(cx, |knowledge, cx| knowledge.leave(cx));
        }
        if let Page::Chat(chat) = &page {
            self.active = Some(chat.entity_id());
        }
        self.page = page;
        self.agent_config = None;
        cx.notify();
    }

    fn mark_open(&mut self, cx: &Context<Self>) {
        if let Page::Chat(chat) = &self.page {
            self.seen.mark(key_text(&chat.read(cx).key()));
        }
    }

    fn render_page(
        &self,
        page: &Page,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match page {
            Page::Chat(chat) => {
                let current = Some((chat.entity_id(), chat.clone()));
                let chats = motion::presence_by("chat", current, window, cx);

                motion::stage(chats, |chat| {
                    chat.update(cx, |chat, cx| {
                        chat.set_back(back, cx);
                        chat.set_shared(false, cx);
                    });
                    chat.clone()
                        .cached(StyleRefinement::default().size_full())
                        .into_any_element()
                })
                .into_any_element()
            }
            Page::New(compose) => {
                compose.update(cx, |compose, _| compose.set_back(back));
                compose.clone().into_any_element()
            }
            Page::Settings(section) => self
                .render_settings(*section, back, window, cx)
                .into_any_element(),
            Page::Search => self.render_finder(back, window, cx),
            Page::Channel(id) => self.render_channel_page(id, back, window, cx),
            Page::Knowledge(knowledge) => {
                knowledge.update(cx, |knowledge, _| knowledge.set_back(back));
                knowledge.clone().into_any_element()
            }
            Page::Inbox => self.render_inbox_page(back, window, cx),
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
                    .child(div().font_semibold().child("No session open"))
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

    fn compose(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui_kit::Div {
        let palette = Palette::of(cx);
        let wide = window.viewport_size().width >= px(WIDE);
        let safe_area = cx
            .try_global::<crate::SafeArea>()
            .map_or_else(|| window.insets().safe_area, |area| (area.0)());

        if MOBILE && window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }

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
            .bg(crate::touch::backdrop(&palette))
            .text_color(palette.text);

        let root = self.keys(root, cx);
        let merged = self.merges(wide, cx);
        cx.set_global(chrome::Corner {
            inset: px(if merged { chrome::INSET } else { 0. }),
            pane: self.corner_pane(),
        });
        let root = match (MOBILE, merged) {
            (true, _) => root,
            (false, true) => root.child(release::guard(window, cx)),
            (false, false) => root
                .child(self.render_title_bar(window, cx))
                .child(release::guard(window, cx)),
        };

        if let Some(state) = self.autoscroll.as_mut() {
            autoscroll::scroll(&self.list.0.borrow().base_handle, state.step(window));
        }
        let root = root
            .children(autoscroll::overlay(
                "autoscroll",
                self.autoscroll.as_ref(),
                cx.entity().downgrade(),
                |this| &mut this.autoscroll,
                &palette,
                window,
                cx,
            ))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<SidebarEdge>, _, cx| {
                    let (min, max) = SIDEBAR_RANGE;
                    this.sidebar_width = f32::from(event.event.position.x).clamp(min, max);
                    cx.notify();
                }),
            )
            .on_drop(cx.listener(|this, _: &SidebarEdge, window, cx| {
                let width = this.sidebar_width;
                this.change(window, cx, |settings| settings.sidebar = width);
            }));

        self.expire_panes(window, cx.reduce_motion());
        let filtering = wide && matches!(self.page, Page::Settings(_));
        if !filtering && !self.settings_filter.read(cx).value().is_empty() {
            self.settings_filter
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        let connected = self.remote.is_some();
        if connected && self.compose.is_none() && !self.devices.is_empty() {
            self.ensure_compose(window, cx);
        }

        let screens = motion::presence("screen", Some(connected), window, cx);
        let mut body = connected.then(|| self.render_body(wide, window, cx));
        let screen = motion::stage(screens, |connected| {
            if *connected {
                body.take().unwrap_or_else(|| div().into_any_element())
            } else {
                self.render_setup(window, cx).into_any_element()
            }
        });

        root.child(div().flex_1().min_h_0().child(screen))
    }

    fn render_body(&self, wide: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::of(cx);
        let current = Some((discriminant(&self.page), self.page.clone()));
        let pages = motion::presence_by("page", current, window, cx);
        let (veil_sidebar, veil_content) = privacy::veiled(cx);

        if !wide || MOBILE {
            let deeper = |page: &Page| !matches!(page, Page::Home);

            return motion::axis(pages, deeper, |page| {
                let unread = match page {
                    Page::Chat(chat) => {
                        let selected = chat.read(cx).key();
                        self.devices.iter().enumerate().any(|(index, device)| {
                            self.visible(index)
                                && match &device.listing {
                                    devices::Listing::Ready(sessions) => {
                                        sessions.iter().any(|entry| {
                                            let key = (
                                                device.remote.id.to_string(),
                                                entry.harness.clone(),
                                                entry.id.clone(),
                                            );
                                            selected != key
                                                && self.seen.unread(
                                                    &key_text(&key),
                                                    entry.updated_at.as_deref(),
                                                )
                                        })
                                    }
                                    _ => false,
                                }
                        })
                    }
                    _ => false,
                };
                let (body, veiled) = match page {
                    Page::Home => (
                        self.side(side::HOME, true, palette.panel, window, cx),
                        veil_sidebar,
                    ),
                    _ => (self.render_page(page, true, window, cx), veil_content),
                };
                let dots = motion::presence(
                    (
                        "chat-unread",
                        match page {
                            Page::Chat(chat) => chat.entity_id().as_u64(),
                            _ => 0,
                        },
                    ),
                    unread.then_some(()),
                    window,
                    cx,
                );
                let dot = motion::slot(dots, |()| {
                    div()
                        .size_2()
                        .rounded_full()
                        .bg(palette.unread)
                        .into_any_element()
                });
                let root = div()
                    .size_full()
                    .relative()
                    .bg(palette.panel)
                    .child(privacy::veil("veil-page", veiled, body, window, cx));
                let root = if matches!(page, Page::Chat(_)) {
                    root.child(
                        div()
                            .absolute()
                            .top(px(13.))
                            .left(px(if MOBILE { 51. } else { 43. }))
                            .child(dot),
                    )
                } else {
                    root
                };
                root.into_any_element()
            })
            .into_any_element();
        }

        let page = motion::stage(pages, |page| self.render_stage(page, window, cx));
        let peeking = !self.sidebar && self.peek;
        let peeks = motion::presence("peek", peeking.then_some(()), window, cx);
        let docked = (self.sidebar || peeks.is_empty()).then(|| {
            let sidebar = self.side(side::DOCKED, false, palette.window, window, cx);
            div()
                .size_full()
                .child(privacy::veil(
                    "veil-sidebar",
                    veil_sidebar,
                    sidebar,
                    window,
                    cx,
                ))
                .with_spring(
                    "sidebar-fade",
                    motion::spring(self.sidebar),
                    |cell, phase| cell.opacity(phase.0.clamp(0., 1.)),
                )
        });
        let rails = motion::presence("rail", (!self.sidebar).then_some(()), window, cx);
        let rail = rails.last().map(|phase| {
            div()
                .id("rail")
                .occlude()
                .absolute()
                .top_0()
                .left_0()
                .bottom_0()
                .opacity(phase.level)
                .child(self.render_rail(window, cx))
        });
        let width = self.sidebar_width;
        let solid = Hsla {
            a: 1.,
            ..palette.window
        }
        .blend(palette.panel);
        let merged = chrome::merged(cx);
        let peek = peeks.last().map(|phase| {
            let shift = (1. - phase.level) * -12.;
            div()
                .id("peek")
                .occlude()
                .absolute()
                .top_0()
                .left(px(shift))
                .bottom_0()
                .w(px(width))
                .border_r_1()
                .border_color(palette.border)
                .bg(solid)
                .shadow_2xl()
                .overflow_hidden()
                .opacity(phase.level)
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.peek_inside = *hovered;
                    if !*hovered {
                        this.peek = false;
                    }
                    cx.notify();
                }))
                .child({
                    let sidebar = self.side(side::PEEK, false, solid, window, cx);
                    privacy::veil("veil-peek", veil_sidebar, sidebar, window, cx)
                })
        });
        let edge = self.sidebar.then(|| {
            gpui_kit::base::resize_handle::<SidebarEdge, SidebarEdge>(
                "sidebar-edge",
                Axis::Horizontal,
            )
            .with_appearance(Rc::new(|_, _, _| Some(div().into_any_element())))
            .inside(HandleEdge::Trailing)
            .on_drag(SidebarEdge, |edge, _, _, cx| cx.new(|_| edge.clone()))
            .on_double_click(cx.listener(|this, _, window, cx| this.reset_sidebar(window, cx)))
        });

        h_flex()
            .size_full()
            .relative()
            .child(
                div()
                    .flex_none()
                    .h_full()
                    .relative()
                    .overflow_hidden()
                    .children(docked)
                    .children(rail)
                    .children(edge)
                    .with_spring(
                        "sidebar",
                        motion::spring(self.sidebar),
                        move |cell, phase| {
                            let open = phase.0.clamp(0., 1.);
                            cell.w(px(rail::RAIL + (width - rail::RAIL) * open))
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
                    .when(merged, |cell| cell.pt_1p5())
                    .child(motion::fade(
                        div()
                            .relative()
                            .size_full()
                            .child(
                                shade::fringe(StyleRefinement::default().shadow_lg(), rems(0.75))
                                    .absolute()
                                    .inset_0(),
                            )
                            .child(
                                div()
                                    .size_full()
                                    .rounded_xl()
                                    .border_1()
                                    .border_color(palette.border)
                                    .bg(palette.panel)
                                    .overflow_hidden()
                                    .child(privacy::veil(
                                        "veil-content",
                                        veil_content,
                                        page,
                                        window,
                                        cx,
                                    )),
                            ),
                        "panel",
                    )),
            )
            .children(peek)
            .when(merged, |body| {
                body.child(self.render_toggle_float(cx))
                    .child(self.render_corner(window, cx))
            })
            .into_any_element()
    }

    fn render_stage(&self, page: &Page, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let composer = self.render_shared_composer(page, window, cx);
        let content = match page {
            Page::Chat(_) if self.paned() => div()
                .size_full()
                .px_1p5()
                .pt_1p5()
                .child(self.render_panes(window, cx))
                .into_any_element(),
            _ => {
                let target = match page {
                    Page::Chat(chat) => Some(chat.entity_id()),
                    _ => None,
                };
                let content = self.render_page(page, false, window, cx);

                self.drop_target(target, content, window, cx)
                    .into_any_element()
            }
        };

        let bare = matches!(page, Page::Home | Page::New(_)) && chrome::merged(cx);
        let strip = bare.then(|| {
            chrome::drag(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(chrome::ROW)),
            )
        });

        v_flex()
            .relative()
            .size_full()
            .child(div().flex_1().min_h_0().child(content))
            .children(composer)
            .children(strip)
            .into_any_element()
    }
}

pub fn header(title: impl IntoElement, cx: &App) -> gpui_kit::Div {
    let inset = chrome::corner(cx).inset;
    let row = h_flex()
        .flex_none()
        .h_9()
        .px_5()
        .gap_2()
        .items_center()
        .child(title);

    if inset > px(0.) {
        chrome::drag(row.pr(inset))
    } else {
        row
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_sides(cx);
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
            .children(self.render_search(window, cx))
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

fn scale_slider(scale: f32) -> SliderState {
    SliderState::new()
        .min(MIN_SCALE * 100.)
        .max(MAX_SCALE * 100.)
        .step(5.)
        .default_value(scale * 100.)
}
