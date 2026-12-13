mod blocks;
mod doc;
mod graph;
mod page;
pub mod store;

use std::collections::HashSet;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, EventEmitter, Global, SharedString, Subscription, Window, div,
    px,
};

use self::page::Page;
use self::store::{Doc, Vault};
use crate::style::Palette;
use crate::workspace::MOBILE;
use crate::{Profile, motion, smooth};

#[derive(Default)]
pub struct LinkClicked(u64, String);

impl Global for LinkClicked {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Doc,
    Graph,
}

#[derive(Clone, PartialEq)]
enum Row {
    Folder {
        path: String,
        name: String,
        depth: usize,
        open: bool,
    },
    Doc {
        key: String,
        title: String,
        depth: usize,
    },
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
    note: Option<SharedString>,
    graph: graph::Layout,
    followed: u64,
    back: bool,
    browsing: bool,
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
            note: None,
            graph: graph::Layout::default(),
            followed,
            back: false,
            browsing: false,
            _subscriptions: vec![following],
        };
        knowledge.reload(cx);

        knowledge
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            self.loaded = true;
            return;
        };
        self.flush(cx);

        let loading = cx
            .background_executor()
            .spawn(async move { store::load(&root) });
        cx.spawn(async move |this, cx| {
            let vault = loading.await;
            let _ = this.update(cx, |this, cx| {
                this.vault = vault;
                this.loaded = true;
                this.page = None;
                this.note = None;
                this.graph.sync(&this.vault.docs);
                cx.notify();
            });
        })
        .detach();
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
        if self.note.is_some() {
            cx.notify();
            return;
        }
        self.open = Some(key);
        self.page = None;
        self.note = None;
        cx.notify();
    }

    pub fn set_device(&mut self, name: String) {
        self.device = name;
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

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let folder = self
            .current()
            .map(|doc| doc.folder().to_owned())
            .unwrap_or_default();

        match store::create(&root, &folder, "Untitled", &self.actor()) {
            Ok(doc) => {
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
            Err(error) => {
                self.note = Some(format!("{error:#}").into());
                cx.notify();
            }
        }
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        self.branch("", 0, &mut rows);

        rows
    }

    fn branch(&self, folder: &str, depth: usize, rows: &mut Vec<Row>) {
        let inside = |path: &str| match path.rsplit_once('/') {
            Some((parent, _)) => parent == folder,
            None => folder.is_empty(),
        };

        for path in self.vault.folders.iter().filter(|path| inside(path)) {
            let open = !self.collapsed.contains(path);
            rows.push(Row::Folder {
                path: path.clone(),
                name: path.rsplit('/').next().unwrap_or(path).to_owned(),
                depth,
                open,
            });
            if open {
                self.branch(path, depth + 1, rows);
            }
        }

        for doc in self.vault.docs.iter().filter(|doc| doc.folder() == folder) {
            rows.push(Row::Doc {
                key: doc.key.clone(),
                title: doc.title.clone(),
                depth,
            });
        }
    }

    fn render_tree(
        &self,
        full: bool,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let rows: Vec<(String, Row)> = self
            .rows()
            .into_iter()
            .map(|row| {
                let key = match &row {
                    Row::Folder { path, .. } => format!("folder/{path}"),
                    Row::Doc { key, .. } => format!("doc/{key}"),
                };
                (key, row)
            })
            .collect();
        let phases = motion::presence_list("kg-tree", rows, window, cx);
        let list = v_flex()
            .id("kg-tree-list")
            .size_full()
            .px_2()
            .py_2()
            .overflow_y_scroll()
            .children(phases.iter().map(|phase| {
                motion::row(phase, self.render_row(&phase.value, palette, window, cx))
            }));

        div()
            .flex_none()
            .h_full()
            .when(full, |tree| tree.w_full())
            .when(!full, |tree| {
                tree.w(px(240.)).border_r_1().border_color(palette.border)
            })
            .child(smooth::region("kg-tree-scroll", list, window, cx))
    }

    fn render_row(
        &self,
        row: &Row,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (key, depth, active, leading, label): (String, usize, bool, AnyElement, String) =
            match row {
                Row::Folder {
                    path,
                    name,
                    depth,
                    open,
                } => (
                    format!("folder/{path}"),
                    *depth,
                    false,
                    div()
                        .flex()
                        .text_color(palette.muted)
                        .child(motion::chevron(
                            SharedString::from(format!("kg-chevron/{path}")),
                            *open,
                        ))
                        .into_any_element(),
                    name.clone(),
                ),
                Row::Doc { key, title, depth } => (
                    format!("doc/{key}"),
                    *depth,
                    self.open.as_deref() == Some(key) && self.view == View::Doc,
                    Icon::new(IconName::FileText)
                        .size_3p5()
                        .text_color(palette.muted)
                        .into_any_element(),
                    title.clone(),
                ),
            };
        let clicked = row.clone();
        let hover = palette.hover;
        let item = h_flex()
            .id(SharedString::from(format!("kg-row/{key}")))
            .map(|item| if MOBILE { item.h_10() } else { item.h_7() })
            .pl(px(8. + depth as f32 * 14.))
            .pr_2()
            .gap_2()
            .relative()
            .rounded_lg()
            .text_sm()
            .child(motion::highlight(
                SharedString::from(format!("kg-selected/{key}")),
                active,
                palette.selected,
            ))
            .child(div().relative().flex().child(leading))
            .child(div().relative().flex_1().min_w_0().truncate().child(label))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| match &clicked {
                Row::Folder { path, .. } => {
                    if !this.collapsed.remove(path) {
                        this.collapsed.insert(path.clone());
                    }
                    cx.notify();
                }
                Row::Doc { key, .. } => this.select(key.clone(), cx),
            }));

        motion::hovered(
            SharedString::from(format!("kg-hover/{key}")),
            item,
            window,
            cx,
            move |item, t| item.bg(hover.opacity(t)),
        )
        .into_any_element()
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
        if self.view == View::Graph && self.graph.step(cx.reduce_motion()) {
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
                row.child(
                    Button::new("kg-back")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::ArrowLeft))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.step_back(cx) {
                                cx.emit(Leave);
                            }
                        })),
                )
            })
            .child(div().font_semibold().child("Knowledge"));
        let header = crate::workspace::header(
            h_flex().flex_1().justify_between().child(title).child(
                h_flex()
                    .gap_1()
                    .child(self.render_switch(&palette, window, cx))
                    .child(
                        Button::new("kg-new")
                            .ghost()
                            .icon(Icon::new(IconName::Plus))
                            .disabled(self.root.is_none())
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
                    )
                    .child(
                        Button::new("kg-reload")
                            .ghost()
                            .icon(Icon::new(IconName::RefreshCw))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    ),
            ),
        )
        .border_b_1()
        .border_color(palette.border);

        let body = if self.back {
            let shown = motion::presence("kg-narrow", Some(self.listing()), window, cx);
            let mut content = Some(content);

            motion::stage(shown, |listing| {
                if *listing {
                    self.render_tree(true, &palette, window, cx)
                        .into_any_element()
                } else {
                    content
                        .take()
                        .map_or_else(|| div().into_any_element(), IntoElement::into_any_element)
                }
            })
        } else {
            h_flex()
                .size_full()
                .child(self.render_tree(false, &palette, window, cx))
                .child(div().flex_1().min_w_0().h_full().child(content))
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
