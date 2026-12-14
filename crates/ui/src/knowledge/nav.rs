use std::cmp::Reverse;
use std::collections::BTreeSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, SharedString, Window, div, px};

use super::store::Doc;
use super::{Knowledge, View};
use crate::style::Palette;
use crate::workspace::MOBILE;
use crate::{menu, motion, smooth};

const RECENT: usize = 4;

#[derive(Clone, PartialEq)]
enum Row {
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
}

impl Row {
    fn key(&self) -> String {
        match self {
            Self::Folder { path, .. } => format!("folder/{path}"),
            Self::Doc { key, .. } => format!("doc/{key}"),
        }
    }
}

#[derive(Clone, PartialEq)]
enum Item {
    Group(&'static str),
    Recent(Row),
    Tags(Vec<String>),
    Tree(Row),
}

impl Knowledge {
    pub fn render_nav(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::of(cx);
        let search = self.search_field(window, cx);
        let query = search.read(cx).value().trim().to_lowercase();
        let filtering = !query.is_empty() || self.tag.is_some();

        let mut items: Vec<(String, Item)> = Vec::new();
        let recent = self.recent();
        if !filtering && !recent.is_empty() {
            items.push(("group/recent".into(), Item::Group("Recent")));
            items.extend(
                recent
                    .into_iter()
                    .map(|row| (format!("recent/{}", row.key()), Item::Recent(row))),
            );
        }
        let tags = self.tags();
        let grouped = !items.is_empty() || !tags.is_empty();
        if !tags.is_empty() {
            items.push(("group/tags".into(), Item::Group("Tags")));
            items.push(("tags".into(), Item::Tags(tags)));
        }
        if grouped {
            items.push(("group/notes".into(), Item::Group("Notes")));
        }
        let mut rows = Vec::new();
        let shown: Vec<&Doc> = (self.vault.docs.iter())
            .filter(|doc| self.matches(doc, &query))
            .collect();
        self.branch("", 0, &shown, filtering, &mut rows);
        items.extend(
            rows.into_iter()
                .map(|row| (format!("tree/{}", row.key()), Item::Tree(row))),
        );

        let phases = motion::presence_list("kg-nav", items, window, cx);
        let list = v_flex()
            .id("kg-nav-list")
            .size_full()
            .pb_3()
            .overflow_y_scroll()
            .children(phases.iter().map(|phase| {
                let item = match &phase.value {
                    Item::Group(title) => div()
                        .px_2()
                        .pt_3()
                        .pb_1()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(*title)
                        .into_any_element(),
                    Item::Recent(row) => self.render_row(row, "recent", &palette, window, cx),
                    Item::Tags(tags) => self.render_tags(tags, &palette, window, cx),
                    Item::Tree(row) => self.render_row(row, "tree", &palette, window, cx),
                };
                motion::row(phase, item)
            }));
        let field = menu::editable(&search).child(menu::input(&search, window, cx, |input| {
            input
                .rounded_lg()
                .px_2()
                .prefix(
                    Icon::new(IconName::Search)
                        .size_4()
                        .text_color(palette.muted),
                )
                .cleanable(true)
        }));

        v_flex()
            .size_full()
            .px_2()
            .child(div().flex_none().pt_3().pb_1().child(field))
            .child(div().flex_1().min_h_0().child(smooth::region(
                "kg-nav-scroll",
                list,
                window,
                cx,
            )))
            .into_any_element()
    }

    fn search_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(search) = self.search.clone() {
            return search;
        }
        let search = cx.new(|cx| menu::field("Search", window, cx));
        self._subscriptions
            .push(cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }));
        self.search = Some(search.clone());

        search
    }

    fn matches(&self, doc: &Doc, query: &str) -> bool {
        let tagged = self.tag.as_ref().is_none_or(|tag| doc.tags.contains(tag));
        let found = query.is_empty()
            || doc.title.to_lowercase().contains(query)
            || doc.body.to_lowercase().contains(query);

        tagged && found
    }

    fn recent(&self) -> Vec<Row> {
        let mut docs: Vec<&Doc> = self.vault.docs.iter().collect();
        docs.sort_by_cached_key(|doc| Reverse(doc.updated.parse::<jiff::Timestamp>().ok()));

        docs.into_iter()
            .take(RECENT)
            .map(|doc| Row::Doc {
                key: doc.key.clone(),
                title: doc.title.clone(),
                depth: 0,
            })
            .collect()
    }

    fn tags(&self) -> Vec<String> {
        let tags: BTreeSet<&String> = self
            .vault
            .docs
            .iter()
            .flat_map(|doc| doc.tags.iter())
            .collect();

        tags.into_iter().cloned().collect()
    }

    fn branch(
        &self,
        folder: &str,
        depth: usize,
        shown: &[&Doc],
        filtering: bool,
        rows: &mut Vec<Row>,
    ) {
        let inside = |path: &str| match path.rsplit_once('/') {
            Some((parent, _)) => parent == folder,
            None => folder.is_empty(),
        };
        let holds = |path: &str| {
            let nested = format!("{path}/");
            (shown.iter()).any(|doc| doc.folder() == path || doc.folder().starts_with(&nested))
        };

        for path in self.vault.folders.iter().filter(|path| inside(path)) {
            if filtering && !holds(path) {
                continue;
            }
            let open = !self.collapsed.contains(path);
            rows.push(Row::Folder {
                path: path.clone(),
                depth,
                open,
            });
            if open {
                self.branch(path, depth + 1, shown, filtering, rows);
            }
        }

        for doc in shown.iter().filter(|doc| doc.folder() == folder) {
            rows.push(Row::Doc {
                key: doc.key.clone(),
                title: doc.title.clone(),
                depth,
            });
        }
    }

    fn render_tags(
        &self,
        tags: &[String],
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chips = tags.iter().map(|tag| {
            let active = self.tag.as_ref() == Some(tag);
            let picked = tag.clone();
            let hover = palette.hover;
            let chip = h_flex()
                .id(SharedString::from(format!("kg-tag/{tag}")))
                .map(|chip| if MOBILE { chip.h_8() } else { chip.h_6() })
                .px_2()
                .relative()
                .rounded_lg()
                .text_xs()
                .text_color(if active { palette.text } else { palette.muted })
                .child(motion::highlight(
                    SharedString::from(format!("kg-tag-on/{tag}")),
                    active,
                    palette.selected,
                ))
                .child(div().relative().child(format!("#{tag}")))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    let same = this.tag.as_ref() == Some(&picked);
                    this.tag = (!same).then(|| picked.clone());
                    cx.notify();
                }));

            motion::hovered(
                SharedString::from(format!("kg-tag-hover/{tag}")),
                chip,
                window,
                cx,
                move |chip, t| chip.bg(hover.opacity(t)),
            )
        });

        h_flex()
            .flex_wrap()
            .gap_1()
            .px_1()
            .children(chips.collect::<Vec<_>>())
            .into_any_element()
    }

    fn render_row(
        &self,
        row: &Row,
        scope: &'static str,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = format!("{scope}/{}", row.key());
        let (depth, active, leading, label): (usize, bool, AnyElement, String) = match row {
            Row::Folder { path, depth, open } => (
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
                path.rsplit('/').next().unwrap_or(path).to_owned(),
            ),
            Row::Doc {
                key: doc,
                title,
                depth,
            } => (
                *depth,
                scope == "tree" && self.open.as_deref() == Some(doc) && self.view == View::Doc,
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
}
