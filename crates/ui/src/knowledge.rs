mod blocks;
mod body;
mod borrow;
mod doc;
mod graph;
mod history;
mod live;
mod menus;
mod nav;
mod page;
mod search;
pub mod settings;
pub mod store;
mod suggest;
mod sync;
mod toc;
mod trash;
mod tree;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Disableable, Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, EventEmitter, Global, SharedString, Subscription, Task,
    Window, div,
};

use self::history::History;
use self::page::Page;
use self::store::{Doc, Edit, Trashed, Vault};
use self::sync::Theirs;
use self::tree::Naming;
use crate::style::Palette;
use crate::touch::{MOBILE, Touch};
use crate::workspace::{back_button, page_title};
use crate::{Profile, motion};

#[derive(Default)]
pub struct LinkClicked(u64, String);

impl Global for LinkClicked {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Doc,
    Graph,
}

pub struct Knowledge {
    root: Option<PathBuf>,
    user: String,
    device: String,
    vault: Vault,
    loaded: bool,
    open: Option<String>,
    view: View,
    collapsed: HashSet<String>,
    page: Option<Page>,
    search: Option<Entity<InputState>>,
    hint: usize,
    holders: borrow::Holders,
    lent: borrow::Texts,
    sending: HashSet<String>,
    unsent: BTreeMap<String, (Doc, Edit)>,
    asked: Option<Instant>,
    note: Option<SharedString>,
    graph: graph::Layout,
    followed: u64,
    back: bool,
    browsing: bool,
    trash: Vec<Trashed>,
    trash_open: bool,
    armed: Option<(String, Task<()>)>,
    naming: Option<Naming>,
    failure: Option<SharedString>,
    conflict: Option<Theirs>,
    history: Option<History>,
    still: Option<doc::Still>,
    backlinks: RefCell<doc::Backlinks>,
    markdown: RefCell<(u64, HashMap<u64, SharedString>)>,
    tree: Option<nav::Tree>,
    cleared: bool,
    remote: Option<atrix_client::Remote>,
    serial: u64,
    pulse: u64,
    hidden: bool,
    _subscriptions: Vec<Subscription>,
}

pub struct Leave;

impl EventEmitter<Leave> for Knowledge {}

impl Knowledge {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let profile = cx.global::<Profile>();
        let root = profile.data_dir.as_deref().map(store::root);
        let user = profile.me.clone();
        let followed = cx.default_global::<LinkClicked>().0;
        let following = cx.observe_global::<LinkClicked>(|this, cx| {
            let LinkClicked(serial, id) = cx.global::<LinkClicked>();
            if *serial != this.followed {
                this.followed = *serial;
                let id = id.clone();
                this.follow(&id, cx);
            }
        });

        let mut knowledge = Self {
            root,
            user,
            device: String::new(),
            vault: Vault::default(),
            loaded: false,
            open: None,
            view: View::Doc,
            collapsed: HashSet::new(),
            page: None,
            search: None,
            hint: 0,
            holders: Default::default(),
            lent: Default::default(),
            sending: HashSet::new(),
            unsent: BTreeMap::new(),
            asked: None,
            note: None,
            graph: graph::Layout::default(),
            followed,
            back: false,
            browsing: false,
            trash: Vec::new(),
            trash_open: false,
            armed: None,
            naming: None,
            failure: None,
            conflict: None,
            history: None,
            still: None,
            backlinks: RefCell::default(),
            markdown: RefCell::default(),
            tree: None,
            cleared: false,
            remote: None,
            serial: 0,
            pulse: 0,
            hidden: false,
            _subscriptions: vec![following],
        };
        knowledge.reload(cx);
        knowledge.watch(cx);

        knowledge
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            self.loaded = true;
            return;
        };
        self.asked = None;
        self.flush(cx);
        let serial = self.serial;

        let loading = cx
            .background_executor()
            .spawn(async move { store::read(&root) });
        cx.spawn(async move |this, cx| {
            let disk = loading.await;
            let _ = this.update(cx, |this, cx| {
                if this.serial != serial {
                    this.reload(cx);
                    return;
                }
                this.loaded = true;
                this.merge(disk, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        self.flush(cx);
        self.naming = None;
        self.cleared = true;
        self.hidden = true;
        cx.notify();
    }

    fn doc(&self, id: &str) -> Option<&Doc> {
        self.vault.docs.iter().find(|doc| doc.id == id)
    }

    fn current(&self) -> Option<&Doc> {
        let key = self.open.as_deref()?;

        self.vault.docs.iter().find(|doc| doc.key == key)
    }

    fn follow(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(key) = self.doc(id).map(|doc| doc.key.clone()) {
            self.select(key, cx);
        }
    }

    fn select(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.vault.docs.iter().any(|doc| doc.key == key) {
            return;
        }
        self.view = View::Doc;
        self.browsing = false;
        if self.open.as_ref() == Some(&key) {
            cx.notify();
            return;
        }
        self.note = None;
        self.flush(cx);
        let kept = (self.current()).is_some_and(|doc| self.unsent.contains_key(&doc.id));
        if self.conflict.is_some() || (self.note.is_some() && !kept) {
            cx.notify();
            return;
        }
        self.keep_still(cx);
        self.open = Some(key);
        self.page = None;
        self.note = None;
        self.history = None;
        cx.notify();
    }

    pub fn set_device(&mut self, name: String) {
        self.device = name;
    }

    pub fn set_remote(&mut self, remote: Option<atrix_client::Remote>) {
        self.remote = remote;
        self.hidden = false;
    }

    pub fn set_back(&mut self, back: bool) {
        self.back = back;
    }

    pub fn step_back(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.back || self.listing() {
            return false;
        }
        self.commit(cx);
        self.flush(cx);
        self.browsing = true;
        cx.notify();

        true
    }

    fn listing(&self) -> bool {
        self.browsing || (self.view == View::Doc && self.open.is_none())
    }

    fn replace(&mut self, doc: Doc, cx: &mut Context<Self>) {
        self.serial += 1;
        match self
            .vault
            .docs
            .iter_mut()
            .find(|known| known.key == doc.key)
        {
            Some(known) => *known = doc,
            None => {
                self.vault.docs.push(doc);
                self.vault.docs.sort_by(|a, b| a.key.cmp(&b.key));
            }
        }
        self.graph.sync(&self.vault.docs);
        cx.notify();
    }

    fn created(&mut self, doc: Doc, window: &mut Window, cx: &mut Context<Self>) {
        let key = doc.key.clone();
        self.replace(doc, cx);
        self.select(key, cx);
        self.ensure_page(window, cx);
        if let Some(page) = self.page.as_ref() {
            page.title.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        }
    }

    fn create(&mut self, folder: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let folder = folder
            .or_else(|| self.current().map(|doc| doc.folder().to_owned()))
            .unwrap_or_else(|| self.writable());

        if self.lent(&format!("{folder}/")) {
            self.create_lent(folder, window, cx);
            return;
        }

        match store::create(&root, &folder, "Untitled", &self.actor()) {
            Ok(doc) => self.created(doc, window, cx),
            Err(error) => {
                self.failure = Some(format!("{error:#}").into());
                cx.notify();
            }
        }
    }

    fn render_switch(&self, palette: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let option =
            |label: &'static str, view: View, window: &mut Window, cx: &mut Context<Self>| {
                let active = self.view == view;
                let muted = palette.muted;
                let text = palette.text;
                let hover = palette.hover;
                let tab = h_flex()
                    .id(label)
                    .h_7()
                    .px_3()
                    .relative()
                    .justify_center()
                    .rounded_lg()
                    .text_sm()
                    .when(MOBILE, |tab| tab.h_10())
                    .text_color(if active { text } else { muted })
                    .child(motion::highlight("kg-view", active, palette.selected))
                    .child(div().relative().child(label))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if view != this.view {
                            this.commit(cx);
                            this.flush(cx);
                        }
                        this.view = view;
                        this.browsing = false;
                        cx.notify();
                    }));

                motion::hovered(
                    SharedString::from(format!("kg-view/{label}")),
                    tab,
                    window,
                    cx,
                    move |tab, t| tab.bg(hover.opacity(t)),
                )
            };

        h_flex()
            .p_0p5()
            .gap_0p5()
            .rounded_lg()
            .border_1()
            .border_color(palette.border)
            .child(option("Note", View::Doc, window, cx))
            .child(option("Graph", View::Graph, window, cx))
    }

    fn render_empty(&self, icon: IconName, label: &'static str, palette: &Palette) -> AnyElement {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .text_sm()
            .text_color(palette.muted)
            .child(Icon::new(icon).size_5())
            .child(label)
            .into_any_element()
    }
}

impl Render for Knowledge {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_page(window, cx);
        let palette = Palette::of(cx);
        if self.view == View::Graph
            && window.is_window_active()
            && self.graph.step(cx.reduce_motion())
        {
            window.request_animation_frame();
        }
        let views = motion::presence("kg-views", Some(self.view), window, cx);
        let content = motion::stage(views, |view| match view {
            View::Graph if self.vault.docs.is_empty() => {
                self.render_empty(IconName::Waypoints, "No notes", &palette)
            }
            View::Graph => self.render_graph(&palette, window, cx),
            View::Doc => self.render_doc(&palette, window, cx),
        });
        let title = h_flex()
            .gap_2()
            .when(self.back, |row| {
                row.child(back_button().on_click(cx.listener(|this, _, _, cx| {
                    if !this.step_back(cx) {
                        cx.emit(Leave);
                    }
                })))
            })
            .min_w_0()
            .child(page_title("Knowledge"));
        let header =
            crate::workspace::header(
                h_flex()
                    .flex_1()
                    .gap_2()
                    .justify_between()
                    .child(title)
                    .child(
                        h_flex()
                            .occlude()
                            .gap_1()
                            .child(self.render_switch(&palette, window, cx))
                            .child(
                                Button::new("kg-new")
                                    .ghost()
                                    .touch()
                                    .icon(Icon::new(IconName::Plus))
                                    .disabled(self.root.is_none())
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.create(None, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("kg-reload")
                                    .ghost()
                                    .touch()
                                    .icon(Icon::new(IconName::RefreshCw))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                            ),
                    ),
                cx,
            );

        let body = if self.back {
            let shown = motion::presence("kg-narrow", Some(self.listing()), window, cx);
            let mut content = Some(content);

            motion::stage(shown, |listing| {
                if *listing {
                    self.render_nav(window, cx)
                } else {
                    content
                        .take()
                        .map_or_else(|| div().into_any_element(), IntoElement::into_any_element)
                }
            })
        } else {
            content
        };

        v_flex()
            .size_full()
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
    }
}

pub fn open_link(url: &SharedString, cx: &mut App) {
    if url.starts_with("kg_") {
        let serial = cx
            .try_global::<LinkClicked>()
            .map_or(1, |clicked| clicked.0 + 1);
        cx.set_global(LinkClicked(serial, url.to_string()));
    } else {
        cx.open_url(url);
    }
}
