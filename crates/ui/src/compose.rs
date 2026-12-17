pub(crate) mod mark;
mod pill;
mod ssh;
pub mod suggest;

pub use pill::{pill, round_button};

use std::cell::Cell;
use std::collections::BTreeMap;
use std::hash::Hash;
use std::rc::Rc;

use agent_client_protocol::v1::schema::SessionConfigOption;
use atrix_client::{Remote, SessionEntry};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{Disableable, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, Context, Div, Entity, EventEmitter, Focusable, KeystrokeEvent,
    PathPromptOptions, Pixels, SharedString, Subscription, Task, WeakEntity, Window, canvas, div,
    px, rems,
};

use self::suggest::{Key, Suggest};
use crate::mention::{self, Target};
use crate::menu::Dropdown;
use crate::settings::Settings;
use crate::style::Palette;
use crate::touch::Touch;
use crate::voice::call;
use crate::voice::mic::{Bar, Mic, MicEvent};
use crate::workspace::{MOBILE, header};
use crate::{agents, draft, menu, motion, options, spawn};

const DRAFT: &str = "home";

const FAILED: &str = "Cannot start a session. Check the folder path and try again.";

const UNREACHABLE: &str = "Cannot reach this device. Make sure Atrix is running on it.";

pub enum ComposeEvent {
    Started(usize, Box<SessionEntry>, String, Vec<Target>),
    Call,
    Back,
}

pub struct Place {
    pub remote: Remote,
    pub folders: Vec<String>,
}

enum Harnesses {
    Loading,
    Failed,
    Ready(Vec<String>),
}

pub struct Compose {
    places: Vec<Place>,
    place: usize,
    harnesses: Harnesses,
    harness: Option<String>,
    folder: Option<String>,
    input: Entity<TextareaState>,
    path: Entity<InputState>,
    mic: Entity<Mic>,
    typing_path: bool,
    chosen: BTreeMap<(String, String), String>,
    busy: bool,
    calling: bool,
    note: Option<SharedString>,
    back: bool,
    kept: Task<()>,
    suggest: Suggest,
    mentions: Vec<Target>,
    ssh: ssh::Ssh,
    card_top: Rc<Cell<Option<Pixels>>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ComposeEvent> for Compose {}

impl Compose {
    pub fn new(
        places: Vec<Place>,
        place: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            let mut input = menu::prompt("Ask anything", window, cx);
            if let Some(text) = draft::load::<String>(DRAFT, cx) {
                input.set_value(text, window, cx);
            }
            input
        });
        let path = cx.new(|cx| menu::field("Folder path", window, cx));
        let mic = cx.new(|cx| Mic::new(input.clone(), cx));
        let compose = cx.entity().downgrade();
        let subscriptions = vec![
            cx.intercept_keystrokes(move |event, window, cx| {
                let _ = compose.update(cx, |this, cx| this.intercept(event, window, cx));
            }),
            cx.observe(&mic, |_, _, cx| cx.notify()),
            cx.subscribe(&mic, |this, _, _: &MicEvent, cx| this.start(cx)),
            cx.subscribe_in(&input, window, |this, _, event, _, cx| match event {
                InputEvent::PressEnter { shift: false, .. } => this.start(cx),
                InputEvent::Change => {
                    this.keep(cx);
                    cx.notify();
                }
                _ => cx.notify(),
            }),
            cx.subscribe_in(&path, window, |this, path, event, window, cx| {
                if let InputEvent::PressEnter { .. } | InputEvent::Blur = event {
                    let typed = path.read(cx).value().trim().to_owned();
                    if !typed.is_empty() {
                        this.choose(typed);
                    }
                    this.typing_path = false;
                    this.input.update(cx, |input, cx| input.focus(window, cx));
                    cx.notify();
                }
            }),
        ];
        let ssh = ssh::Ssh::new(window, cx);

        let mut compose = Self {
            places,
            place: 0,
            harnesses: Harnesses::Loading,
            harness: None,
            folder: None,
            input,
            path,
            mic,
            typing_path: false,
            chosen: BTreeMap::new(),
            busy: false,
            calling: false,
            note: None,
            back: false,
            kept: Task::ready(()),
            suggest: Suggest::default(),
            mentions: Vec::new(),
            ssh,
            card_top: Rc::default(),
            _subscriptions: subscriptions,
        };
        compose.pick_place(place, cx);
        compose.load_workspaces(cx);

        compose
    }

    pub fn prefer(&mut self, place: usize, cx: &mut Context<Self>) {
        if place != self.place && place < self.places.len() {
            self.pick_place(place, cx);
        }
    }

    pub fn set_back(&mut self, back: bool) {
        self.back = back;
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub fn update_places(&mut self, places: Vec<Place>, cx: &mut Context<Self>) {
        let current = self.places.get(self.place).map(|place| place.remote.id);
        let place = current
            .and_then(|id| places.iter().position(|place| place.remote.id == id))
            .unwrap_or(0);
        let changed = places.len() != self.places.len()
            || place != self.place
            || matches!(self.harnesses, Harnesses::Failed);
        self.places = places;
        if changed {
            self.pick_place(place, cx);
        } else if self.folder.is_none() {
            self.folder = self
                .places
                .get(place)
                .and_then(|it| it.folders.first().cloned());
            cx.notify();
        }
    }

    fn pick_place(&mut self, place: usize, cx: &mut Context<Self>) {
        let Some(remote) = self.places.get(place).map(|place| place.remote.clone()) else {
            return;
        };

        self.place = place;
        self.harnesses = Harnesses::Loading;
        self.note = None;
        self.folder = self.places[place].folders.first().cloned();
        cx.notify();

        let listed = spawn(cx, async move { remote.harnesses().await });
        cx.spawn(async move |this, cx| {
            let Ok(listed) = listed.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.place != place {
                    return;
                }
                match listed {
                    Ok(harnesses) => {
                        let allowed = this.allowed(&harnesses);
                        let keep = this
                            .harness
                            .clone()
                            .filter(|harness| allowed.contains(harness));
                        let harness = keep.or_else(|| allowed.first().cloned());
                        this.harnesses = Harnesses::Ready(harnesses);
                        this.pick_harness(harness, cx);
                    }
                    Err(error) => {
                        log::warn!("cannot list harnesses: {error:#}");
                        this.harnesses = Harnesses::Failed;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_harness(&mut self, harness: Option<String>, cx: &mut Context<Self>) {
        self.harness = harness;
        self.learn(cx);
        cx.notify();
    }

    fn learn(&mut self, cx: &mut Context<Self>) {
        let Some(harness) = self.harness.clone() else {
            return;
        };
        let known = Settings::get(cx)
            .options
            .get(&harness)
            .is_some_and(|options| !options.is_empty());
        let Some(remote) = self
            .places
            .get(self.place)
            .map(|place| place.remote.clone())
        else {
            return;
        };
        if known {
            return;
        }

        let asked = harness.clone();
        let probed = spawn(cx, async move { remote.options(&asked).await });
        cx.spawn(async move |this, cx| {
            let options = match probed.await {
                Ok(Ok(options)) => options,
                Ok(Err(error)) => {
                    log::warn!("cannot read the options of {harness}: {error:#}");
                    return;
                }
                Err(_) => return,
            };
            let _ = this.update(cx, |_, cx| {
                Settings::remember(&harness, &options, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn options(&self, cx: &Context<Self>) -> Vec<SessionConfigOption> {
        let Some(harness) = &self.harness else {
            return Vec::new();
        };
        let mut options = Settings::get(cx)
            .options
            .get(harness)
            .cloned()
            .unwrap_or_default();
        for (option, value) in Settings::defaults(harness, cx) {
            options::choose(&mut options, &option, &value);
        }
        for ((owner, option), value) in &self.chosen {
            if owner == harness {
                options::choose(&mut options, option, value);
            }
        }

        options
    }

    fn configure(&mut self, option: String, value: String, default: bool, cx: &mut Context<Self>) {
        let Some(harness) = self.harness.clone() else {
            return;
        };

        if default {
            Settings::set_default(&harness, &option, &value, cx);
        }
        self.chosen.insert((harness, option), value);
        cx.notify();
    }

    fn browse(&mut self, window: &Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select folder".into()),
        });

        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.choose(path.display().to_string());
                cx.notify();
            });
        })
        .detach();
    }

    fn choose(&mut self, folder: String) {
        self.folder = Some(folder);
        self.note = None;
    }

    fn type_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.folder.clone().unwrap_or_default();
        self.typing_path = true;
        self.path.update(cx, |path, cx| {
            path.set_value(current, window, cx);
            path.focus(window, cx);
            path.select_all(window, cx);
        });
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_owned();
        let workspace = self.ssh.current().cloned();
        let folder = match &workspace {
            Some(workspace) => Some(workspace.root.clone()),
            None => self.folder.clone(),
        };
        let (Some(harness), Some(folder), Some(place)) =
            (self.harness.clone(), folder, self.places.get(self.place))
        else {
            return;
        };
        if (text.is_empty() && !self.calling) || self.busy || self.ssh.busy {
            return;
        }

        let remote = place.remote.clone();
        let place = self.place;
        let config = options::chosen(&self.options(cx));
        let mcp = Settings::get(cx).atrix_mcp;
        self.busy = true;
        self.note = None;
        cx.notify();

        let ssh = workspace.as_ref().map(|workspace| workspace.id.clone());
        let created = spawn(cx, async move {
            remote
                .create(&harness, &folder, &config, mcp, ssh.as_deref())
                .await
        });
        cx.spawn(async move |this, cx| {
            let Ok(created) = created.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match created {
                    Ok(entry) => {
                        let mentions = std::mem::take(&mut this.mentions);
                        cx.emit(ComposeEvent::Started(
                            place,
                            Box::new(entry),
                            text,
                            mentions,
                        ));
                        if std::mem::take(&mut this.calling) {
                            cx.emit(ComposeEvent::Call);
                        }
                    }
                    Err(error) => {
                        this.calling = false;
                        log::warn!("cannot start a session: {error:#}");
                        this.note = Some(match &workspace {
                            Some(_) => format!(
                                "Cannot start the session: {error:#}. Connect again and retry."
                            )
                            .into(),
                            None => FAILED.into(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn call(&mut self, cx: &mut Context<Self>) {
        self.calling = true;
        self.start(cx);
        self.calling &= self.busy;
    }

    pub fn card_top(&self) -> Option<Pixels> {
        self.card_top.get()
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.mentions.clear();
        self.keep(cx);
    }

    fn intercept(&mut self, event: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.input.focus_handle(cx).is_focused(window) || event.keystroke.modifiers.modified() {
            return;
        }

        let text = self.input.read(cx).value().to_string();
        let mut hits = mention::hits(&self.suggest, &text, None, cx);
        match self.suggest.key(&event.keystroke.key, &text, hits.len()) {
            Key::Pass => return,
            Key::Moved => {}
            Key::Pick(ix) => self.mention(hits.swap_remove(ix), window, cx),
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn mention(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        mention::take_query(&self.input, window, cx);
        if !self.mentions.contains(&target) {
            self.mentions.push(target);
        }
        cx.notify();
    }

    fn unmention(&mut self, uri: &str, cx: &mut Context<Self>) {
        self.mentions.retain(|target| target.uri() != uri);
        cx.notify();
    }

    fn render_mentions(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let items = self
            .mentions
            .iter()
            .map(|target| (target.uri(), target.clone()))
            .collect();

        chips("compose-mentions", items, window, cx, |target, cx| {
            let palette = Palette::of(cx);
            let uri = target.uri();
            let label = mention::chip(&target.entry.harness, target.entry.label(), &palette);
            let close = Button::new(SharedString::from(format!("unmention-{uri}")))
                .on_click(cx.listener(move |this, _, _, cx| this.unmention(&uri, cx)));

            chip(label.pl_1(), close, &palette)
        })
    }

    fn keep(&mut self, cx: &mut Context<Self>) {
        self.kept = draft::keep(DRAFT, cx, |this: &Self, cx| {
            let text = this.input.read(cx).value().to_string();
            (!text.trim().is_empty()).then_some(text)
        });
    }

    fn agent_picker(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = match &self.harnesses {
            Harnesses::Ready(list) => self.allowed(list),
            _ => Vec::new(),
        };
        let label = match (&self.harnesses, &self.harness) {
            (Harnesses::Loading, _) => "Loading agents".to_owned(),
            (Harnesses::Failed, _) => "No connection".to_owned(),
            (_, Some(harness)) => agents::name(harness),
            (_, None) => "No agent installed".to_owned(),
        };
        let logo = matches!(self.harnesses, Harnesses::Ready(_))
            .then(|| self.harness.as_deref().and_then(crate::assets::logo))
            .flatten();
        let shown = motion::presence("agent-label", Some((logo, label)), window, cx);
        let view = cx.entity().downgrade();
        let current = self.harness.clone();

        Button::new("agent")
            .ghost()
            .xsmall()
            .child(motion::slot(shown, |(logo, label)| {
                h_flex()
                    .gap_1()
                    .items_center()
                    .children(logo.map(|path| Icon::empty().path(path).size_3p5()))
                    .child(label.clone())
                    .into_any_element()
            }))
            .disabled(list.is_empty())
            .cursor_pointer()
            .dropdown(Anchor::BottomLeft, move |mut menu, _, _| {
                menu = menu.min_w(px(200.));
                for harness in &list {
                    let view = view.clone();
                    let picked = harness.clone();
                    let item = PopupMenuItem::new(agents::name(harness))
                        .checked(current.as_ref() == Some(harness))
                        .on_click(move |_, _, cx| {
                            let picked = picked.clone();
                            let _ = view.update(cx, |this, cx| this.pick_harness(Some(picked), cx));
                        });
                    let item = match crate::assets::logo(harness) {
                        Some(path) => item.icon(Icon::empty().path(path)),
                        None => item,
                    };
                    menu = menu.item(item);
                }
                menu
            })
    }

    fn place_picker(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let names: Vec<String> = self
            .places
            .iter()
            .map(|place| place.remote.name.clone())
            .collect();
        let current = self.place;
        let chosen = self.ssh.chosen.clone();
        let view = cx.entity().downgrade();
        let shown = match self.ssh.current() {
            Some(workspace) => (IconName::Server, workspace.label()),
            None => (
                IconName::Monitor,
                names.get(current).cloned().unwrap_or_default(),
            ),
        };
        let label = motion::presence("place-label", Some(shown), window, cx);
        let workspaces: Vec<(String, String)> = match self.local_host() {
            Some(_) => self
                .ssh
                .list
                .iter()
                .map(|workspace| (workspace.id.clone(), workspace.name()))
                .collect(),
            None => Vec::new(),
        };
        let ssh = self.local_host().is_some();

        Button::new("place")
            .ghost()
            .xsmall()
            .child(motion::slot(label, |(icon, label)| {
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(Icon::new(*icon).size_3p5())
                    .child(SharedString::from(label.clone()))
                    .into_any_element()
            }))
            .cursor_pointer()
            .dropdown(Anchor::TopLeft, move |mut menu, _, _| {
                menu = menu.min_w(px(200.));
                for (index, name) in names.iter().enumerate() {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .icon(Icon::new(IconName::Monitor))
                            .checked(chosen.is_none() && index == current)
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.leave_workspace();
                                    this.pick_place(index, cx);
                                });
                            }),
                    );
                }
                if !ssh {
                    return menu;
                }
                menu = menu.separator();
                for (id, name) in &workspaces {
                    let view = view.clone();
                    let picked = id.clone();
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .icon(Icon::new(IconName::Server))
                            .checked(chosen.as_ref() == Some(id))
                            .on_click(move |_, _, cx| {
                                let picked = picked.clone();
                                let _ = view.update(cx, |this, cx| this.pick_workspace(picked, cx));
                            }),
                    );
                }
                let view = view.clone();
                menu.item(
                    PopupMenuItem::new("Add SSH workspace")
                        .icon(Icon::new(IconName::ServerPlus))
                        .on_click(move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| this.open_form(window, cx));
                        }),
                )
            })
    }

    fn folder_picker(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let local = self
            .places
            .get(self.place)
            .is_some_and(|place| place.remote.local.is_some());
        let recent: Vec<String> = self
            .places
            .get(self.place)
            .map(|place| place.folders.iter().take(8).cloned().collect())
            .unwrap_or_default();
        let label = self
            .folder
            .as_deref()
            .map_or_else(|| "Choose a folder".to_owned(), short);
        let current = self.folder.clone();
        let view = cx.entity().downgrade();
        let label = motion::presence("folder-label", Some(label), window, cx);

        Button::new("folder")
            .ghost()
            .xsmall()
            .icon(Icon::new(IconName::Folder))
            .child(motion::slot(label, |label| {
                SharedString::from(label.clone()).into_any_element()
            }))
            .when_some(self.folder.clone(), |button, folder| button.tooltip(folder))
            .cursor_pointer()
            .dropdown(Anchor::TopLeft, move |mut menu, _, _| {
                menu = menu.min_w(px(260.)).max_h(px(360.)).scrollable(true);
                for folder in &recent {
                    let view = view.clone();
                    let picked = folder.clone();
                    menu = menu.item(
                        PopupMenuItem::new(folder.clone())
                            .checked(current.as_ref() == Some(folder))
                            .on_click(move |_, _, cx| {
                                let picked = picked.clone();
                                let _ = view.update(cx, |this, cx| {
                                    this.choose(picked);
                                    cx.notify();
                                });
                            }),
                    );
                }
                if !recent.is_empty() {
                    menu = menu.separator();
                }
                if local {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new("Browse folders")
                            .icon(Icon::new(IconName::FolderOpen))
                            .on_click(move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| this.browse(window, cx));
                            }),
                    );
                }
                let view = view.clone();
                menu.item(
                    PopupMenuItem::new("Enter a path")
                        .icon(Icon::new(IconName::TextCursorInput))
                        .on_click(move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| this.type_path(window, cx));
                        }),
                )
            })
    }
}

pub fn chip(label: impl IntoElement, close: Button, palette: &Palette) -> Div {
    h_flex()
        .gap_0p5()
        .pl_1()
        .pr_1()
        .py_0p5()
        .rounded_md()
        .bg(palette.bubble)
        .child(label)
        .child(
            close
                .ghost()
                .xsmall()
                .icon(Icon::new(IconName::X))
                .cursor_pointer(),
        )
}

pub fn chips<K: Hash + Eq + Clone + 'static, T: Clone + 'static, V: 'static>(
    id: &'static str,
    items: Vec<(K, T)>,
    window: &mut Window,
    cx: &mut Context<V>,
    chip: impl Fn(&T, &mut Context<V>) -> Div,
) -> Option<AnyElement> {
    let row = motion::presence(
        SharedString::from(format!("{id}-row")),
        (!items.is_empty()).then_some(()),
        window,
        cx,
    );
    let chips: Vec<_> = motion::presence_list(id, items, window, cx)
        .iter()
        .map(|phase| motion::show(phase, chip(&phase.value, cx)))
        .collect();

    row.first()
        .map(|phase| motion::row(phase, h_flex().flex_wrap().gap_2().pb_2().children(chips)))
}

pub fn pick<V: 'static>(
    view: WeakEntity<V>,
    configure: fn(&mut V, String, String, bool, &mut Context<V>),
) -> options::Pick {
    Rc::new(move |option, value, default, _, cx| {
        let _ = view.update(cx, |this, cx| configure(this, option, value, default, cx));
    })
}

fn short(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(path)
        .to_owned()
}

impl Compose {
    fn render_chips(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pick = pick(cx.entity().downgrade(), Self::configure);
        let options = self.options(cx);
        let defaults = self
            .harness
            .as_deref()
            .map(|harness| Settings::defaults(harness, cx))
            .unwrap_or_default();
        let harness = self.harness.clone().unwrap_or_default();
        let choices = motion::presence_by(
            "compose-options",
            (!options.is_empty()).then(|| (harness.clone(), (harness, options))),
            window,
            cx,
        );

        h_flex()
            .items_center()
            .gap_1()
            .min_w_0()
            .child(self.agent_picker(window, cx))
            .child(motion::slot(choices, |(harness, options)| {
                options::render(
                    format!("compose-option/{harness}"),
                    options,
                    &defaults,
                    &pick,
                    palette,
                    window,
                    cx,
                )
                .into_any_element()
            }))
            .child(self.mic.clone())
            .child(call::launcher("compose-call", window, cx, Self::call))
            .into_any_element()
    }

    fn render_action(
        &self,
        voice: bool,
        busy: bool,
        ready: bool,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if voice {
            round_button("compose-voice", palette, cx)
                .icon(Icon::new(IconName::Mic))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.mic.update(cx, |mic, cx| mic.toggle(window, cx));
                }))
                .into_any_element()
        } else {
            let enabled = ready && !busy;
            round_button("send", palette, cx)
                .icon(Icon::new(IconName::ArrowUp))
                .loading(busy)
                .disabled(!enabled)
                .when(enabled, |button| button.cursor_pointer())
                .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
                .into_any_element()
        }
    }
}

impl Render for Compose {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let focused = self.input.focus_handle(cx).is_focused(window);
        let typed = !self.input.read(cx).value().trim().is_empty();
        let placed = self.folder.is_some() || self.ssh.chosen.is_some();
        let ready = typed && self.harness.is_some() && placed && !self.busy && !self.ssh.busy;
        let dictating = self.mic.read(cx).active();
        let bar = motion::presence("compose-bar", dictating.then_some(()), window, cx);
        let bar_shown = !bar.is_empty();
        let multiline = self.input.read(cx).display_map().wrap_row_count() > 1;
        let expanded = multiline || bar_shown || MOBILE;
        let voice = !typed && Mic::shown(cx);
        let action = motion::presence_by(
            "compose-action",
            (!dictating).then_some(((voice, self.busy), (voice, self.busy))),
            window,
            cx,
        );
        let action = motion::slot(action, |(voice, busy)| {
            self.render_action(*voice, *busy, ready, &palette, cx)
        })
        .into_any_element();
        let chips = self.render_chips(&palette, window, cx);

        let hits = if focused {
            mention::hits(&self.suggest, &self.input.read(cx).value(), None, cx)
        } else {
            Vec::new()
        };
        let picker = mention::render(&self.suggest, hits, 0., window, cx, Self::mention);
        let input = menu::editable(&self.input)
            .flex_1()
            .min_w_0()
            .child(Textarea::new(&self.input).appearance(false).px_0().w_full());
        let mentions = self.render_mentions(window, cx);
        let text = div().flex_1().min_w_0().children(mentions).child(input);
        let inline = !dictating && !expanded;
        let row = h_flex().w_full().items_center().gap_1().child(text);
        let mut composer = pill("compose-focus", focused, expanded, &palette);
        composer = if inline {
            composer.child(row.child(chips).child(action))
        } else {
            let mut composer = composer.child(row.child(action));
            if bar_shown {
                composer = composer.child(motion::band(bar, |_| {
                    Bar::new(&self.mic).into_any_element()
                }));
            } else {
                composer =
                    composer.child(h_flex().w_full().items_center().gap_1().pl_1().child(chips));
            }
            composer
        };

        let root = self.ssh.current().map(|workspace| workspace.root.clone());
        let typing = motion::presence("compose-folder", Some((self.typing_path, root)), window, cx);
        let folder = motion::slot(typing, |(typing, root)| match (typing, root) {
            (_, Some(root)) => self.render_root(root, window, cx),
            (true, None) => div()
                .w(rems(18.))
                .child(menu::input(&self.path, window, cx, |input| input.xsmall()))
                .into_any_element(),
            (false, None) => self.folder_picker(window, cx).into_any_element(),
        });
        let place = h_flex()
            .gap_0p5()
            .items_center()
            .text_color(palette.muted)
            .child(self.place_picker(window, cx))
            .child(
                Icon::new(IconName::ChevronRight)
                    .size_3()
                    .text_color(palette.muted),
            )
            .child(folder);

        let message = (self.note.clone())
            .or_else(|| self.mic.read(cx).error())
            .map(|note| (true, note))
            .or_else(|| {
                matches!(self.harnesses, Harnesses::Failed)
                    .then(|| (false, SharedString::from(UNREACHABLE)))
            });
        let notes = motion::slot(
            motion::presence("compose-note", message, window, cx),
            |(danger, text)| {
                div()
                    .text_sm()
                    .text_color(if *danger {
                        palette.danger
                    } else {
                        palette.muted
                    })
                    .child(text.clone())
                    .into_any_element()
            },
        );

        let body = v_flex()
            .w_full()
            .max_w(rems(40.))
            .gap_2()
            .child(motion::rise(
                div()
                    .relative()
                    .w_full()
                    .children(picker)
                    .child(composer)
                    .child(card_probe(self.card_top.clone())),
                "compose",
            ))
            .child(h_flex().px_1().child(place))
            .child(self.render_ssh(window, cx))
            .child(notes);
        let (center, bottom) = if MOBILE {
            (None, Some(body))
        } else {
            (Some(body), None)
        };

        v_flex()
            .size_full()
            .when(self.back, |page| {
                page.child(header(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("back")
                                .ghost()
                                .small()
                                .touch()
                                .icon(Icon::new(IconName::ArrowLeft))
                                .cursor_pointer()
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(ComposeEvent::Back))),
                        )
                        .child(div().font_semibold().child("New session")),
                ))
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .gap_10()
                    .px_4()
                    .child(mark::Logo::new(if MOBILE { 2.5 } else { 3. }))
                    .children(center),
            )
            .children(bottom.map(|body| div().w_full().px_3().pb_2().child(body)))
    }
}

fn card_probe(card: Rc<Cell<Option<Pixels>>>) -> impl IntoElement {
    canvas(
        move |bounds, _, _| card.set(Some(bounds.top())),
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}
