use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use atrix_client::{ConfigFile, ConfigFormat, Remote};
use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, SharedString, Subscription, Task, WeakEntity, Window, div,
    px, rems,
};

use super::page_title;
use super::preferences::{card, reveal, row};
use super::{Section, Workspace, header, outdated};
use crate::config_tree::{Doc, Kind, Leaf, Node, Step};
use crate::style::Palette;
use crate::touch::Touch;
use crate::{menu, motion, smooth, spawn};

const DEBOUNCE: Duration = Duration::from_millis(600);

const SAVED_FOR: Duration = Duration::from_millis(1600);

const FIELD: f32 = 16.;

pub struct AgentConfig {
    harness: String,
    remote: Remote,
    files: Option<Result<Vec<File>, String>>,
    inputs: HashMap<String, (Entity<InputState>, Subscription)>,
    areas: HashMap<String, (Entity<TextareaState>, Subscription)>,
    raws: HashMap<usize, Entity<TextareaState>>,
    expanded: HashSet<String>,
    search: (Entity<InputState>, Subscription),
    outer: Entity<InputState>,
}

struct File {
    path: String,
    format: ConfigFormat,
    exists: bool,
    text: String,
    doc: Option<Doc>,
    nodes: Vec<Node>,
    raw: bool,
    saved: Option<Instant>,
    error: Option<String>,
    pending: Option<Task<()>>,
}

impl File {
    fn new(file: ConfigFile) -> Self {
        let exists = file.content.is_some();
        let text = file.content.unwrap_or_default();
        let doc = exists.then(|| Doc::parse(file.format, &text)).flatten();

        File {
            path: file.path,
            format: file.format,
            exists,
            text,
            nodes: doc.as_ref().map(Doc::nodes).unwrap_or_default(),
            doc,
            raw: false,
            saved: None,
            error: None,
            pending: None,
        }
    }

    fn form(&self) -> bool {
        self.exists && !self.raw && self.doc.is_some()
    }

    fn hit(&self, query: &str) -> bool {
        self.form() && self.nodes.iter().any(|node| hit(node, query))
    }

    fn name(&self) -> &str {
        self.path.rsplit(['/', '\\']).next().unwrap_or(&self.path)
    }
}

impl AgentConfig {
    pub fn new(
        harness: String,
        remote: Remote,
        outer: Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let loaded = spawn(cx, {
            let remote = remote.clone();
            let harness = harness.clone();
            async move { remote.configs(&harness).await }
        });
        cx.spawn(async move |this, cx| {
            let files = match loaded.await {
                Ok(Ok(files)) => Ok(files.into_iter().map(File::new).collect()),
                Ok(Err(error)) => Err(error.to_string()),
                Err(_) => Err("The device stopped answering. Reopen the page.".to_owned()),
            };
            let _ = this.update(cx, |this, cx| {
                this.files = Some(files);
                cx.notify();
            });
        })
        .detach();
        cx.on_release(|this, cx| this.finish(cx)).detach();
        let search = cx.new(|cx| menu::field("Search", window, cx));
        let subscription = cx.subscribe(&search, |_, _, event, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        });

        AgentConfig {
            harness,
            remote,
            files: None,
            inputs: HashMap::new(),
            areas: HashMap::new(),
            raws: HashMap::new(),
            expanded: HashSet::new(),
            search: (search, subscription),
            outer,
        }
    }

    pub(super) fn search(&self) -> &Entity<InputState> {
        &self.search.0
    }

    fn query(&self, cx: &App) -> String {
        let own = self.search.0.read(cx).value().trim().to_lowercase();

        if own.is_empty() {
            self.outer.read(cx).value().trim().to_lowercase()
        } else {
            own
        }
    }

    pub(super) fn matches(&self, query: &str) -> bool {
        let Some(Ok(files)) = &self.files else {
            return false;
        };

        self.shown()
            .into_iter()
            .any(|index| files[index].hit(query))
    }

    pub fn harness(&self) -> &str {
        &self.harness
    }

    fn file(&mut self, index: usize) -> Option<&mut File> {
        self.files.as_mut()?.as_mut().ok()?.get_mut(index)
    }

    fn shown(&self) -> Vec<usize> {
        let Some(Ok(files)) = &self.files else {
            return Vec::new();
        };
        let existing: Vec<usize> = (0..files.len()).filter(|&i| files[i].exists).collect();

        if existing.is_empty() && !files.is_empty() {
            vec![0]
        } else {
            existing
        }
    }

    fn edited(
        &mut self,
        index: usize,
        edit: impl FnOnce(&mut Doc) -> Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.file(index) else {
            return;
        };
        let Some(doc) = file.doc.as_mut() else {
            return;
        };

        match edit(doc) {
            Ok(()) => {
                file.nodes = doc.nodes();
                file.error = None;
                file.pending = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(DEBOUNCE).await;
                    let _ = this.update(cx, |this, cx| this.flush(index, cx));
                }));
            }
            Err(error) => file.error = Some(error),
        }
        cx.notify();
    }

    fn flush(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(file) = self.file(index) else {
            return;
        };
        file.pending = None;
        let Some(text) = file.doc.as_ref().map(Doc::text) else {
            return;
        };

        self.save(index, text, false, cx);
    }

    fn finish(&self, cx: &App) {
        let Some(Ok(files)) = &self.files else {
            return;
        };

        for file in files.iter().filter(|file| file.pending.is_some()) {
            let Some(text) = file.doc.as_ref().map(Doc::text) else {
                continue;
            };
            let (remote, harness) = (self.remote.clone(), self.harness.clone());
            let (path, base) = (file.path.clone(), file.exists.then(|| file.text.clone()));
            drop(spawn(cx, async move {
                let saved = remote.save_config(&harness, &path, base.as_deref(), &text);
                if let Err(error) = saved.await {
                    log::warn!("cannot save {path}: {error:#}");
                }
            }));
        }
    }

    fn save(&mut self, index: usize, text: String, reload: bool, cx: &mut Context<Self>) {
        let Some((path, base)) = self
            .file(index)
            .map(|file| (file.path.clone(), file.exists.then(|| file.text.clone())))
        else {
            return;
        };
        let remote = self.remote.clone();
        let harness = self.harness.clone();
        let done = spawn(cx, async move {
            remote
                .save_config(&harness, &path, base.as_deref(), &text)
                .await
                .map(|()| text)
        });

        cx.spawn(async move |this, cx| {
            let result = match done.await {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(_) => Err("The device stopped answering. Try again.".to_owned()),
            };
            let _ = this.update(cx, |this, cx| this.saved(index, result, reload, cx));
            cx.background_executor().timer(SAVED_FOR).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn saved(
        &mut self,
        index: usize,
        result: Result<String, String>,
        reload: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.file(index) else {
            return;
        };

        match result {
            Ok(text) => {
                file.exists = true;
                file.error = None;
                file.saved = Some(Instant::now());
                if reload {
                    file.doc = Doc::parse(file.format, &text);
                    file.nodes = file.doc.as_ref().map(Doc::nodes).unwrap_or_default();
                    file.raw = file.raw && file.doc.is_some();
                    let prefix = format!("{index}/");
                    self.inputs.retain(|key, _| !key.starts_with(&prefix));
                    self.areas.retain(|key, _| !key.starts_with(&prefix));
                }
                if let Some(file) = self.file(index) {
                    file.text = text;
                }
            }
            Err(error) => file.error = Some(error),
        }
        cx.notify();
    }

    fn toggle_raw(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(file) = self.file(index) else {
            return;
        };
        file.raw = !file.raw;
        if file.raw {
            self.raws.remove(&index);
        }
        cx.notify();
    }

    fn save_raw(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(area) = self.raws.get(&index) else {
            return;
        };
        let text = area.read(cx).value().to_string();

        self.save(index, text, true, cx);
    }

    fn create(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(format) = self.file(index).map(|file| file.format) else {
            return;
        };

        self.save(index, Doc::empty(format).to_owned(), true, cx);
    }

    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(files)) = &self.files else {
            return;
        };
        let mut wanted = Vec::new();
        let mut raws = Vec::new();
        let known = |key: &str| self.inputs.contains_key(key) || self.areas.contains_key(key);

        for index in self.shown() {
            let Some(file) = files.get(index) else {
                continue;
            };
            if file.form() {
                collect(index, &file.nodes, &known, &mut wanted);
            } else if file.exists && !self.raws.contains_key(&index) {
                let text = file
                    .doc
                    .as_ref()
                    .map_or_else(|| file.text.clone(), Doc::text);
                raws.push((index, text));
            }
        }

        for (key, path, leaf, text) in wanted {
            match &leaf {
                Leaf::List(..) => {
                    let index = index_of(&key);
                    let area = cx.new(|cx| {
                        TextareaState::new(window, cx)
                            .auto_grow(1, 8)
                            .default_value(text)
                    });
                    let subscription =
                        cx.subscribe_in(&area, window, move |this, area, event, _, cx| {
                            if let InputEvent::Change = event {
                                let input = area.read(cx).value().to_string();
                                this.edited(index, |doc| doc.set_input(&path, &leaf, &input), cx);
                            }
                        });
                    self.areas.insert(key, (area, subscription));
                }
                _ => {
                    let index = index_of(&key);
                    let input = cx.new(|cx| menu::field("", window, cx).default_value(text));
                    let subscription =
                        cx.subscribe_in(&input, window, move |this, input, event, _, cx| {
                            if let InputEvent::Change = event {
                                let value = input.read(cx).value().to_string();
                                this.edited(index, |doc| doc.set_input(&path, &leaf, &value), cx);
                            }
                        });
                    self.inputs.insert(key, (input, subscription));
                }
            }
        }

        for (index, text) in raws {
            let area = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(8, 28)
                    .default_value(text)
            });
            self.raws.insert(index, area);
        }
    }

    fn render_file(
        &self,
        index: usize,
        file: &File,
        query: &str,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = |part: &str| SharedString::from(format!("config-{part}/{index}"));
        let fresh = file.saved.is_some_and(|at| at.elapsed() < SAVED_FOR);
        let saved = motion::presence(key("saved"), fresh.then_some(()), window, cx);
        let error = file.error.clone().filter(|_| file.form() || !file.exists);
        let error = motion::presence(key("error"), error, window, cx);
        let editable = file.format != ConfigFormat::Jsonc && (file.doc.is_some() || !file.exists);
        let muted = palette.muted;
        let danger = palette.danger;

        let action = if file.exists {
            editable.then(|| {
                Button::new(key("raw"))
                    .small()
                    .ghost()
                    .label("Edit raw")
                    .selected(file.raw)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_raw(index, cx)))
                    .into_any_element()
            })
        } else {
            Some(
                Button::new(key("create"))
                    .small()
                    .outline()
                    .label("Create")
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.create(index, cx)))
                    .into_any_element(),
            )
        };

        let head = row("File").child(
            h_flex()
                .flex_1()
                .min_w_0()
                .justify_end()
                .gap_2()
                .child(motion::slot(saved, move |_| {
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Saved")
                        .into_any_element()
                }))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .text_color(muted)
                        .child(SharedString::from(file.path.clone())),
                )
                .children(action),
        );

        let mode = file.exists.then_some(file.form());
        let body = motion::presence_by(key("mode"), mode.map(|form| (form, form)), window, cx);

        let content = v_flex()
            .child(head)
            .child(motion::band(error, move |error| {
                div()
                    .pb_3()
                    .text_sm()
                    .text_color(danger)
                    .child(SharedString::from(error.clone()))
                    .into_any_element()
            }))
            .child(motion::band(body, |form| {
                if *form {
                    v_flex()
                        .children(self.render_nodes(index, &file.nodes, query, palette, window, cx))
                        .into_any_element()
                } else {
                    self.render_raw(index, file, palette, window, cx)
                }
            }));

        card(palette, content).into_any_element()
    }

    fn render_raw(
        &self,
        index: usize,
        file: &File,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(area) = self.raws.get(&index) else {
            return div().into_any_element();
        };
        let error = file.error.clone().filter(|_| !file.form());
        let error = motion::presence(
            SharedString::from(format!("config-raw-error/{index}")),
            error,
            window,
            cx,
        );
        let danger = palette.danger;

        v_flex()
            .gap_2()
            .pb_3()
            .child(Textarea::new(area).text_sm())
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(motion::slot(error, move |error| {
                                div()
                                    .text_sm()
                                    .text_color(danger)
                                    .child(SharedString::from(error.clone()))
                                    .into_any_element()
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("config-save/{index}")))
                            .small()
                            .primary()
                            .label(format!("Save {}", file.name()))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| this.save_raw(index, cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_nodes(
        &self,
        index: usize,
        nodes: &[Node],
        query: &str,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        nodes
            .iter()
            .map(|node| {
                let element = match &node.kind {
                    Kind::Leaf(leaf) => self.render_leaf(index, node, leaf, palette, window, cx),
                    Kind::Group(_) => self.render_group(index, node, query, palette, window, cx),
                };
                let id = format!("config-keep/{index}/{}", node.id());

                reveal(
                    id,
                    query.is_empty() || hit(node, query),
                    element,
                    window,
                    cx,
                )
            })
            .collect()
    }

    fn render_leaf(
        &self,
        index: usize,
        node: &Node,
        leaf: &Leaf,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = format!("{index}/{}", node.id());
        let line = row(node.key.clone());
        let control = match leaf {
            Leaf::Bool(on) => {
                let path = node.path.clone();
                Switch::new(SharedString::from(format!("config-switch/{key}")))
                    .checked(*on)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        let checked = *checked;
                        this.edited(index, |doc| doc.set_bool(&path, checked), cx);
                    }))
                    .into_any_element()
            }
            Leaf::List(..) => match self.areas.get(&key) {
                Some((area, _)) => div()
                    .w(rems(FIELD))
                    .child(Textarea::new(area).text_sm())
                    .into_any_element(),
                None => div().into_any_element(),
            },
            Leaf::Text(_) | Leaf::Number(..) => match self.inputs.get(&key) {
                Some((input, _)) => div()
                    .w(rems(FIELD))
                    .child(menu::input(input, window, cx, |input| input.small()))
                    .into_any_element(),
                None => div().into_any_element(),
            },
            Leaf::Fixed(text) => div()
                .text_sm()
                .text_color(palette.muted)
                .child(SharedString::from(text.clone()))
                .into_any_element(),
        };

        line.child(control).into_any_element()
    }

    fn render_group(
        &self,
        index: usize,
        node: &Node,
        query: &str,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = format!("{index}/{}", node.id());
        let found =
            !query.is_empty() && !node.key.to_lowercase().contains(query) && hit(node, query);
        let inner = if found { query } else { "" };
        let open = self.expanded.contains(&key) || found;
        let shown = motion::presence(
            SharedString::from(format!("config-group/{key}")),
            open.then_some(()),
            window,
            cx,
        );
        let toggle = key.clone();
        let header = row(node.key.clone())
            .id(SharedString::from(format!("config-head/{key}")))
            .cursor_pointer()
            .child(motion::chevron(
                SharedString::from(format!("config-chevron/{key}")),
                open,
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.expanded.remove(&toggle) {
                    this.expanded.insert(toggle.clone());
                }
                cx.notify();
            }));

        v_flex()
            .child(header)
            .child(motion::band(shown, |_| {
                v_flex()
                    .mb_3()
                    .px_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(palette.selected)
                    .overflow_hidden()
                    .child(div().mt(px(-1.)).children(self.render_nodes(
                        index,
                        members(node),
                        inner,
                        palette,
                        window,
                        cx,
                    )))
                    .into_any_element()
            }))
            .into_any_element()
    }
}

fn collect(
    index: usize,
    nodes: &[Node],
    known: &dyn Fn(&str) -> bool,
    wanted: &mut Vec<(String, Vec<Step>, Leaf, String)>,
) {
    for node in nodes {
        match &node.kind {
            Kind::Group(children) => collect(index, children, known, wanted),
            Kind::Leaf(leaf) => {
                let key = format!("{index}/{}", node.id());
                if known(&key) {
                    continue;
                }
                let text = match leaf {
                    Leaf::Text(text) | Leaf::Number(text, _) => text.clone(),
                    Leaf::List(items, _) => items.join("\n"),
                    Leaf::Bool(_) | Leaf::Fixed(_) => continue,
                };
                wanted.push((key, node.path.clone(), leaf.clone(), text));
            }
        }
    }
}

fn members(node: &Node) -> &[Node] {
    match &node.kind {
        Kind::Group(children) => children,
        Kind::Leaf(_) => &[],
    }
}

fn hit(node: &Node, query: &str) -> bool {
    if node.key.to_lowercase().contains(query) {
        return true;
    }

    match &node.kind {
        Kind::Group(children) => children.iter().any(|child| hit(child, query)),
        Kind::Leaf(_) => false,
    }
}

fn index_of(key: &str) -> usize {
    key.split('/')
        .next()
        .and_then(|index| index.parse().ok())
        .unwrap_or_default()
}

impl Render for AgentConfig {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prepare(window, cx);

        let palette = Palette::of(cx);
        let failure = match &self.files {
            Some(Err(error)) => Some(error.clone()),
            _ => None,
        };
        let failure = motion::presence("config-failure", failure, window, cx);
        let empty = matches!(&self.files, Some(Ok(files)) if files.is_empty());
        let empty = motion::presence("config-empty", empty.then_some(()), window, cx);
        let query = self.query(cx);
        let files: Vec<AnyElement> = match &self.files {
            Some(Ok(files)) => self
                .shown()
                .into_iter()
                .filter_map(|index| {
                    let file = files.get(index)?;
                    let element = self.render_file(index, file, &query, &palette, window, cx);
                    let element = div().w_full().pb_3().child(element);
                    let shown = query.is_empty() || file.hit(&query);

                    Some(reveal(
                        format!("config-file/{index}"),
                        shown,
                        element,
                        window,
                        cx,
                    ))
                })
                .collect(),
            _ => Vec::new(),
        };
        let (muted, danger) = (palette.muted, palette.danger);

        v_flex()
            .w_full()
            .mt_2()
            .children(files)
            .child(motion::band(empty, move |_| {
                div()
                    .py_2()
                    .text_sm()
                    .text_color(muted)
                    .child("No settings file")
                    .into_any_element()
            }))
            .child(motion::band(failure, move |error| {
                div()
                    .py_2()
                    .text_sm()
                    .text_color(danger)
                    .child(SharedString::from(error.clone()))
                    .into_any_element()
            }))
    }
}

impl Workspace {
    pub(super) fn open_agent_config(
        &mut self,
        harness: String,
        remote: Remote,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let outer = self.settings_filter.clone();
        let config = cx.new(|cx| AgentConfig::new(harness, remote, outer, window, cx));
        self.agent_config = Some(config);
        cx.notify();
    }

    pub(super) fn render_settings(
        &self,
        section: Section,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let config = self
            .agent_config
            .clone()
            .filter(|_| section == Section::Agents);
        let pages = motion::presence("agent-config-page", Some(config), window, cx);

        motion::stage(pages, |page| match page {
            Some(config) => self.render_agent_config(config, back, window, cx),
            None => self.render_settings_pages(section, back, window, cx),
        })
        .into_any_element()
    }

    fn render_agent_config(
        &self,
        config: &Entity<AgentConfig>,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = crate::agents::name(config.read(cx).harness());
        let field = menu::search(config.read(cx).search(), window, cx);
        let field = div()
            .when(back, |row| row.px_4())
            .when(!back, |row| row.px_6())
            .pb_1()
            .child(div().w_full().max_w(rems(40.)).child(field));
        let body = v_flex()
            .id("agent-config-body")
            .text_sm()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .when(back, |body| body.px_4())
            .when(!back, |body| body.px_6())
            .pb_6()
            .child(div().w_full().max_w(rems(40.)).child(config.clone()));
        let body = smooth::region("agent-config-scroll", body, window, cx);

        v_flex()
            .size_full()
            .child(header(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("agent-config-back")
                            .ghost()
                            .small()
                            .touch()
                            .icon(Icon::new(IconName::ArrowLeft))
                            .occlude()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.agent_config = None;
                                cx.notify();
                            })),
                    )
                    .child(page_title(name)),
                cx,
            ))
            .child(field)
            .child(h_flex().flex_1().min_h_0().items_start().child(body))
            .into_any_element()
    }
}

pub(super) fn gear(harness: &str, view: &WeakEntity<Workspace>) -> AnyElement {
    let view = view.clone();
    let harness = harness.to_owned();

    outdated::icon(
        SharedString::from(format!("agent-config/{harness}")),
        IconName::Settings,
        "Settings",
    )
    .on_click(move |_, window, cx: &mut App| {
        let harness = harness.clone();
        let _ = view.update(cx, |this, cx| {
            let Some(remote) = this.devices.first().map(|device| device.remote.clone()) else {
                return;
            };
            this.open_agent_config(harness, remote, window, cx);
        });
    })
    .into_any_element()
}
