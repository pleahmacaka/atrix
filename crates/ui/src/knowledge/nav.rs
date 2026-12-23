use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use atrix_client::replica::top;
use atrix_client::vaults::META;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Window, div, rems};

use super::menus::{area_menu, folder_menu, vault_menu};
use super::search::{Query, natural};
use super::store::{Doc, Trashed};
use super::tree::Target;
use super::{Knowledge, View};
use crate::style::Palette;
use crate::workspace::{MOBILE, line};
use crate::{menu, motion, smooth};

#[derive(Clone, PartialEq)]
enum Row {
    Vault {
        name: String,
        open: bool,
        archived: bool,
        remote: bool,
    },
    Folder {
        path: String,
        depth: usize,
        open: bool,
    },
    Doc {
        key: String,
        title: String,
        depth: usize,
    },
    Naming {
        depth: usize,
    },
}

impl Row {
    fn key(&self) -> String {
        match self {
            Self::Vault { name, .. } => format!("vault/{name}"),
            Self::Folder { path, .. } => format!("folder/{path}"),
            Self::Doc { key, .. } => format!("doc/{key}"),
            Self::Naming { .. } => "naming".to_owned(),
        }
    }
}

#[derive(Clone, PartialEq)]
enum Item {
    Failure(SharedString),
    Tree(Row),
    TrashHead(bool, usize),
    Trashed(Trashed),
}

pub(super) struct Tree {
    serial: u64,
    text: SharedString,
    collapsed: HashSet<String>,
    naming: Option<Target>,
    rows: Vec<Row>,
}

struct Look {
    depth: usize,
    active: bool,
    dim: bool,
    leading: AnyElement,
    label: String,
}

impl Knowledge {
    pub(super) fn archived(&self, key: &str) -> bool {
        let name = top(key);
        (self.vault.vaults.iter()).any(|vault| vault.name == name && vault.archived)
    }

    pub(super) fn writable(&self) -> String {
        (self.vault.vaults.iter())
            .find(|vault| vault.name != META && !vault.archived)
            .map_or_else(
                || atrix_client::vaults::FIRST.to_owned(),
                |vault| vault.name.clone(),
            )
    }

    pub fn nav_mark(&self, cx: &App) -> u64 {
        let mut mark = DefaultHasher::new();
        self.serial.hash(&mut mark);
        self.open.hash(&mut mark);
        (self.view == View::Doc).hash(&mut mark);
        self.hint.hash(&mut mark);
        self.cleared.hash(&mut mark);
        self.trash_open.hash(&mut mark);
        self.failure.hash(&mut mark);
        for path in &self.collapsed {
            path.hash(&mut mark);
        }
        for item in &self.trash {
            (&item.slot, &item.title).hash(&mut mark);
        }
        for (name, holder) in &self.holders {
            (name, holder.is_some()).hash(&mut mark);
        }
        if let Some((armed, _)) = &self.armed {
            armed.hash(&mut mark);
        }
        if let Some(naming) = &self.naming {
            (&naming.target, naming.input.entity_id()).hash(&mut mark);
        }
        if let Some(search) = &self.search {
            search.read(cx).value().hash(&mut mark);
        }

        mark.finish()
    }

    pub fn render_nav(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::of(cx);
        let search = self.search_field(window, cx);
        if std::mem::take(&mut self.cleared) {
            search.update(cx, |input, cx| input.set_value("", window, cx));
        }
        let text = search.read(cx).value();
        let items = self.items(&text);

        let phases = motion::presence_list("kg-nav", items, window, cx);
        let list = v_flex()
            .id("kg-nav-list")
            .size_full()
            .pt_1()
            .pb_3()
            .overflow_y_scroll()
            .children(phases.iter().map(|phase| {
                let item = match &phase.value {
                    Item::Failure(failure) => line::inset(div())
                        .pt_2()
                        .text_xs()
                        .text_color(palette.danger)
                        .child(failure.clone())
                        .into_any_element(),
                    Item::Tree(row) => self.render_row(row, &palette, window, cx),
                    Item::TrashHead(open, count) => {
                        self.render_trash_head(*open, *count, &palette, window, cx)
                    }
                    Item::Trashed(item) => self.render_trashed(item, &palette, window, cx),
                };
                motion::row(phase, item)
            }));
        let field = menu::search(&search, window, cx);
        let field = self.render_search(&search, field, &palette, window, cx);
        let view = cx.entity().downgrade();

        v_flex()
            .size_full()
            .px_2()
            .child(
                div()
                    .flex_none()
                    .pt_3()
                    .pb_1()
                    .when(MOBILE, |row| row.px_2())
                    .child(field),
            )
            .child(
                div()
                    .id("kg-nav-area")
                    .flex_1()
                    .min_h_0()
                    .child(smooth::region("kg-nav-scroll", list, window, cx))
                    .context_menu(move |popup, _, _| area_menu(popup, &view)),
            )
            .into_any_element()
    }

    fn rows(&mut self, text: &SharedString, query: &Query) -> Vec<Row> {
        let naming = self.naming.as_ref().map(|naming| &naming.target);
        if let Some(tree) = self.tree.as_ref()
            && tree.serial == self.serial
            && tree.text == *text
            && tree.naming.as_ref() == naming
            && tree.collapsed == self.collapsed
        {
            return tree.rows.clone();
        }
        let shown: Vec<&Doc> = (self.vault.docs.iter())
            .filter(|doc| query.matches(doc))
            .collect();
        let mut rows = Vec::new();
        self.vaults(&shown, !query.is_empty(), &mut rows);
        self.tree = Some(Tree {
            serial: self.serial,
            text: text.clone(),
            collapsed: self.collapsed.clone(),
            naming: naming.cloned(),
            rows: rows.clone(),
        });

        rows
    }

    fn items(&mut self, text: &SharedString) -> Vec<(String, Item)> {
        let query = Query::parse(text);
        let filtering = !query.is_empty();
        let mut items: Vec<(String, Item)> = Vec::new();
        if let Some(failure) = self.failure.clone() {
            items.push(("failure".into(), Item::Failure(failure)));
        }
        for (name, holder) in &self.holders {
            if holder.is_none() {
                let text = super::borrow::offline(name);
                items.push((format!("offline/{name}"), Item::Failure(text.into())));
            }
        }
        items.extend(
            (self.rows(text, &query).into_iter())
                .map(|row| (format!("tree/{}", row.key()), Item::Tree(row))),
        );
        if !filtering && !self.trash.is_empty() {
            items.push((
                "trash".into(),
                Item::TrashHead(self.trash_open, self.trash.len()),
            ));
            if self.trash_open {
                items.extend((self.trash.iter()).map(|item| {
                    (
                        format!("trashed/{}", item.slot),
                        Item::Trashed(item.clone()),
                    )
                }));
            }
        }

        items
    }

    fn search_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(search) = self.search.clone() {
            return search;
        }
        let search = cx.new(|cx| menu::field("Search", window, cx));
        self._subscriptions
            .push(cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.hint = 0;
                    cx.notify();
                }
            }));
        self.search = Some(search.clone());

        search
    }

    fn vaults(&self, shown: &[&Doc], filtering: bool, rows: &mut Vec<Row>) {
        if !filtering
            && self
                .naming
                .as_ref()
                .is_some_and(|naming| naming.target == Target::Vault)
        {
            rows.push(Row::Naming { depth: 0 });
        }
        let mut names: Vec<(String, bool)> = (self.vault.vaults.iter())
            .map(|vault| (vault.name.clone(), vault.archived))
            .collect();
        names.retain(|(name, _)| name != META);
        names.insert(0, (META.to_owned(), false));
        for folder in self.vault.folders.iter().filter(|path| !path.contains('/')) {
            let holds = shown.iter().any(|doc| top(&doc.key) == folder);
            if holds && !names.iter().any(|(name, _)| name == folder) {
                names.push((folder.clone(), false));
            }
        }

        for (name, archived) in names {
            let holds = shown.iter().any(|doc| top(&doc.key) == name);
            if filtering && !holds {
                continue;
            }
            let open = filtering || !self.collapsed.contains(&name);
            rows.push(Row::Vault {
                remote: self.vault.remote.contains(&name),
                name: name.clone(),
                open,
                archived,
            });
            if open {
                self.branch(&name, 1, shown, filtering, rows);
            }
        }
    }

    fn branch(
        &self,
        folder: &str,
        depth: usize,
        shown: &[&Doc],
        filtering: bool,
        rows: &mut Vec<Row>,
    ) {
        let inside = |path: &str| {
            path.rsplit_once('/')
                .is_some_and(|(parent, _)| parent == folder)
        };
        let holds = |path: &str| {
            let nested = format!("{path}/");
            (shown.iter()).any(|doc| doc.folder() == path || doc.folder().starts_with(&nested))
        };
        let adding = (self.naming.as_ref())
            .is_some_and(|naming| naming.target == Target::Folder(folder.to_owned()));
        if adding && !filtering {
            rows.push(Row::Naming { depth });
        }

        let mut folders: Vec<&String> = self
            .vault
            .folders
            .iter()
            .filter(|path| inside(path))
            .collect();
        folders.sort_by(|a, b| natural(a, b));
        for path in folders {
            if filtering && !holds(path) {
                continue;
            }
            let open = filtering || !self.collapsed.contains(path);
            rows.push(Row::Folder {
                path: path.clone(),
                depth,
                open,
            });
            if open {
                self.branch(path, depth + 1, shown, filtering, rows);
            }
        }

        let mut docs: Vec<&&Doc> = shown.iter().filter(|doc| doc.folder() == folder).collect();
        docs.sort_by(|a, b| natural(&a.title, &b.title));
        for doc in docs {
            rows.push(Row::Doc {
                key: doc.key.clone(),
                title: doc.title.clone(),
                depth,
            });
        }
    }

    fn renaming(&self, row: &Row) -> bool {
        let Some(naming) = self.naming.as_ref() else {
            return false;
        };

        match row {
            Row::Vault { name, .. } => naming.target == Target::RenameVault(name.clone()),
            Row::Folder { path, .. } => naming.target == Target::RenameFolder(path.clone()),
            Row::Doc { key, .. } => naming.target == Target::RenameDoc(key.clone()),
            Row::Naming { .. } => true,
        }
    }

    fn look(&self, row: &Row, palette: &Palette) -> Look {
        let icon = |name: IconName| {
            Icon::new(name)
                .size_3p5()
                .text_color(palette.muted)
                .into_any_element()
        };

        match row {
            Row::Vault {
                name,
                archived,
                remote,
                ..
            } => Look {
                depth: 0,
                active: false,
                dim: *archived,
                leading: icon(match (name == META, *archived, *remote) {
                    (true, _, _) => IconName::BookMarked,
                    (_, true, _) => IconName::Archive,
                    (_, _, true) if self.holders.get(name).is_some_and(Option::is_none) => {
                        IconName::CloudOff
                    }
                    (_, _, true) => IconName::Cloud,
                    _ => IconName::Vault,
                }),
                label: name.clone(),
            },
            Row::Folder { path, depth, open } => Look {
                depth: *depth,
                active: false,
                dim: self.archived(&format!("{path}/")),
                leading: div()
                    .flex()
                    .text_color(palette.muted)
                    .child(motion::chevron(
                        SharedString::from(format!("kg-chevron/{path}")),
                        *open,
                    ))
                    .into_any_element(),
                label: path.rsplit('/').next().unwrap_or(path).to_owned(),
            },
            Row::Doc { key, title, depth } => Look {
                depth: *depth,
                active: self.open.as_deref() == Some(key) && self.view == View::Doc,
                dim: self.archived(key),
                leading: icon(IconName::FileText),
                label: title.clone(),
            },
            Row::Naming { depth } => Look {
                depth: *depth,
                active: false,
                dim: false,
                leading: icon(if *depth == 0 {
                    IconName::Vault
                } else {
                    IconName::Folder
                }),
                label: String::new(),
            },
        }
    }

    fn render_label(
        &self,
        row: &Row,
        key: &str,
        label: String,
        cx: &mut Context<Self>,
    ) -> (bool, AnyElement) {
        let naming = self
            .renaming(row)
            .then(|| self.naming.as_ref().map(|naming| naming.input.clone()))
            .flatten();
        let editing = naming.is_some();
        let view = cx.entity().downgrade();
        let text = menu::inline_name(
            SharedString::from(format!("kg-label/{key}")),
            SharedString::from(label),
            naming.as_ref(),
            rems(0.875),
            move |_, cx| {
                let _ = view.update(cx, |this, cx| this.cancel_naming(cx));
            },
            cx,
        );

        (editing, text.into_any_element())
    }

    fn render_confirm(
        &self,
        row: &Row,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Row::Vault { name, .. } = row else {
            return None;
        };
        let armed = self.armed.as_ref().map(|(key, _)| key.as_str());
        let storage = format!("storage/{name}");
        let pending = if armed == Some(format!("vault/{name}").as_str()) {
            Some(false)
        } else if armed == Some(storage.as_str()) {
            Some(true)
        } else {
            None
        };
        let shown = motion::presence(
            SharedString::from(format!("kg-vault-confirm/{name}")),
            pending,
            window,
            cx,
        );
        let name = name.clone();

        Some(
            motion::slot(shown, |storage| {
                let name = name.clone();
                let storage = *storage;
                Button::new(SharedString::from(format!(
                    "kg-vault-confirm-button/{name}"
                )))
                .danger()
                .xsmall()
                .label(if storage {
                    "Remove local copy"
                } else {
                    "Delete"
                })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if storage {
                        this.set_storage(&name, true, cx);
                    } else {
                        this.delete_vault(&name, cx);
                    }
                }))
                .into_any_element()
            })
            .into_any_element(),
        )
    }

    fn render_row(
        &self,
        row: &Row,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = row.key();
        let look = self.look(row, palette);
        let (editing, text) = self.render_label(row, &key, look.label, cx);
        let confirm = self.render_confirm(row, window, cx);
        let clicked = row.clone();
        let hover = palette.hover;
        let item = h_flex().id(SharedString::from(format!("kg-row/{key}")));
        let item = line::nested(item, look.depth)
            .map(|item| if MOBILE { item.h_10() } else { item.h_7() })
            .relative()
            .rounded_lg()
            .text_sm()
            .when(look.dim, |item| item.opacity(0.6))
            .when(matches!(row, Row::Vault { .. }), |item| {
                item.font_weight(gpui_kit::FontWeight::MEDIUM)
            })
            .child(motion::highlight(
                SharedString::from(format!("kg-selected/{key}")),
                look.active,
                palette.selected,
            ))
            .child(line::icon(look.leading))
            .child(div().relative().flex_1().min_w_0().child(text))
            .children(confirm.map(|confirm| div().relative().child(confirm)))
            .when(!editing, |item| {
                item.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| match &clicked {
                        Row::Vault { name: path, .. } | Row::Folder { path, .. } => {
                            if !this.collapsed.remove(path) {
                                this.collapsed.insert(path.clone());
                            }
                            cx.notify();
                        }
                        Row::Doc { key, .. } => this.select(key.clone(), cx),
                        Row::Naming { .. } => {}
                    }))
            });
        let item = motion::hovered(
            SharedString::from(format!("kg-hover/{key}")),
            item,
            window,
            cx,
            move |item, t| item.bg(hover.opacity(t)),
        );
        let view = cx.entity().downgrade();
        let shelf = div()
            .id(SharedString::from(format!("kg-menu/{key}")))
            .child(item);

        match row {
            Row::Vault {
                name,
                archived,
                remote,
                ..
            } => {
                let (name, archived, remote) = (name.clone(), *archived, *remote);
                shelf
                    .context_menu(move |popup, _, _| {
                        vault_menu(popup, &view, &name, archived, remote)
                    })
                    .into_any_element()
            }
            Row::Folder { path, .. } => {
                let path = path.clone();
                let locked = self.archived(&format!("{path}/"));
                shelf
                    .context_menu(move |popup, _, _| folder_menu(popup, &view, &path, locked))
                    .into_any_element()
            }
            Row::Doc { key, .. } => {
                let menu = Self::doc_menu(key.clone(), cx);
                shelf.context_menu(menu).into_any_element()
            }
            Row::Naming { .. } => shelf.into_any_element(),
        }
    }
}
