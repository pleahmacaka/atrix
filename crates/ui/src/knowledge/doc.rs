use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use atrix_client::replica::top;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState, Textarea};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt, ThemeStyled, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnimationExt, AnyElement, App, Context, Div, Entity, KeyDownEvent, SharedString,
    Window, div, point, px, relative, rems,
};

use super::page::{Page, Stamp};
use super::store::{self, Actor, Doc, Link};
use super::{Knowledge, toc};
use crate::menu::Dropdown;
use crate::pop::{Close, Pop};
use crate::style::Palette;
use crate::touch::Touch;
use crate::{agents, menu, motion, smooth};

pub(super) const BODY: f32 = 0.875;

pub(super) const LINE: f32 = 1.6;

const FOUND: usize = 8;

// a multi-line input always pads its text by the size inset, 4px at xsmall
const TITLE_INSET: f32 = 4.;

#[derive(Default)]
pub(super) struct Backlinks {
    serial: u64,
    id: String,
    links: Rc<Vec<Link>>,
}

impl Knowledge {
    fn title_of(&self, id: &str) -> String {
        self.doc(id)
            .map_or_else(|| id.to_owned(), |doc| doc.title.clone())
    }

    pub(super) fn keep_still(&mut self, cx: &App) {
        if let Some((doc, page)) = self.current().zip(self.page.as_ref()) {
            self.still = Some(Still::capture(doc, page, cx));
        }
    }

    fn backlinks(&self, doc: &Doc) -> Rc<Vec<Link>> {
        let mut cache = self.backlinks.borrow_mut();
        if cache.serial == self.serial && cache.id == doc.id {
            return cache.links.clone();
        }
        let links: Vec<Link> = (self.vault.docs.iter())
            .filter(|other| other.id != doc.id)
            .filter_map(|other| {
                let link = other.edges().into_iter().find(|link| link.to == doc.id)?;
                Some(Link {
                    to: other.id.clone(),
                    rel: link.rel,
                })
            })
            .collect();
        let links = Rc::new(links);
        *cache = Backlinks {
            serial: self.serial,
            id: doc.id.clone(),
            links: links.clone(),
        };

        links
    }

    pub(super) fn markdown(&self, text: &str, here: &str) -> SharedString {
        let mut cache = self.markdown.borrow_mut();
        if cache.0 != self.serial {
            *cache = (self.serial, HashMap::new());
        }

        (cache.1)
            .entry(fingerprint((here, text)))
            .or_insert_with(|| {
                store::linked_markdown(text, |target| self.resolve(target, here)).into()
            })
            .clone()
    }

    pub(super) fn render_doc(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.current().zip(self.page.as_ref());
        let shown = match open {
            Some((doc, _)) => Sheet::Note(doc.id.clone()),
            None if !self.loaded => Sheet::Empty("Loading"),
            None if self.vault.docs.is_empty() => Sheet::Empty("No notes"),
            None => Sheet::Empty("No note open"),
        };
        let shown = motion::presence("kg-mode", Some(shown), window, cx);
        let content = motion::stage(shown, |shown| {
            let id = match shown {
                Sheet::Note(id) => id,
                Sheet::Empty(label) => {
                    return self.render_empty(IconName::Library, label, palette);
                }
            };
            let live = open.filter(|(doc, _)| doc.id == *id);
            let still = self.still.as_ref().filter(|still| still.id == *id);
            let (key, sheet) = match (live, still) {
                (Some((doc, page)), _) => {
                    (&doc.key, self.render_page(doc, page, palette, window, cx))
                }
                (None, Some(still)) => (&still.key, self.render_still(still, palette)),
                (None, None) => return div().into_any_element(),
            };
            let body = v_flex()
                .id(SharedString::from(format!("kg-doc/{key}")))
                .size_full()
                .overflow_y_scroll()
                .child(
                    div()
                        .w_full()
                        .max_w(rems(48.))
                        .px_8()
                        .py_6()
                        .mx_auto()
                        .child(sheet),
                );

            div()
                .relative()
                .size_full()
                .children(live.map(|(_, page)| toc::viewport(page)))
                .child(smooth::region(
                    SharedString::from(format!("kg-doc-scroll/{key}")),
                    body,
                    window,
                    cx,
                ))
                .into_any_element()
        });

        content.into_any_element()
    }

    fn render_still(&self, still: &Still, palette: &Palette) -> Div {
        let chips = |items: Vec<String>| {
            h_flex().flex_wrap().gap_1().children(
                items
                    .into_iter()
                    .map(|item| chip(palette).child(SharedString::from(item))),
            )
        };
        let text = |value: &str, empty: &'static str| {
            if value.trim().is_empty() {
                div().text_color(palette.muted).child(empty)
            } else {
                div().child(SharedString::from(value.to_owned()))
            }
        };
        let links = still
            .links
            .iter()
            .map(|link| format!("{} {}", link.rel, self.title_of(&link.to)))
            .collect();

        v_flex()
            .gap_5()
            .child(
                div()
                    .text_2xl()
                    .line_height(rems(2.))
                    .font_semibold()
                    .child(SharedString::from(still.title.clone())),
            )
            .child(
                v_flex()
                    .gap_1()
                    .text_sm()
                    .child(property(
                        "Description",
                        text(&still.description, "Empty"),
                        palette,
                    ))
                    .child(property("Tags", chips(still.tags.clone()), palette))
                    .child(property("Scope", text(&still.scope, "network"), palette))
                    .child(property("Links", chips(links), palette))
                    .child(property("Created", text(&ago(&still.created), ""), palette))
                    .child(property("Updated", text(&ago(&still.updated), ""), palette)),
            )
            .child(div())
            .child(div().h_px().bg(palette.border))
            .child(
                v_flex()
                    .w_full()
                    .text_size(rems(BODY))
                    .children(still.blocks.iter().map(|(id, text, loose)| {
                        let gap = if *loose { rems(0.75) } else { rems(0.25) };
                        let shown = if text.trim().is_empty() {
                            div().h(rems(BODY * LINE)).into_any_element()
                        } else {
                            let markdown = self.markdown(text, top(&still.key));
                            TextView::markdown(
                                SharedString::from(format!(
                                    "kg-block/{}/{id}/{:x}",
                                    still.key,
                                    fingerprint(text)
                                )),
                                markdown,
                            )
                            .w_full()
                            .line_height(relative(LINE))
                            .selectable(false)
                            .scrollable(false)
                            .into_any_element()
                        };

                        div().w_full().pt(gap).child(shown)
                    })),
            )
    }

    fn render_page(
        &self,
        doc: &Doc,
        page: &Page,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let saved = motion::presence("kg-saved", page.saved.map(|_| ()), window, cx);
        let notes = motion::presence("kg-note", self.note.clone(), window, cx);
        let muted = palette.muted;
        let danger = palette.danger;

        v_flex()
            .gap_5()
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(
                        menu::editable(&page.title).flex_1().min_w_0().child(
                            Textarea::new(&page.title)
                                .appearance(false)
                                .xsmall()
                                .mx(px(-TITLE_INSET))
                                .text_2xl()
                                .line_height(rems(2.))
                                .font_semibold(),
                        ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(rems(3.))
                            .pt_2()
                            .text_xs()
                            .text_color(muted)
                            .child(motion::slot(saved, |_| {
                                div().child("Saved").into_any_element()
                            })),
                    )
                    .child(self.render_tools(doc, page, palette, window, cx)),
            )
            .child(self.render_properties(doc, page, palette, window, cx))
            .child(self.render_conflict(palette, window, cx))
            .child(motion::band(notes, |note| {
                div()
                    .text_sm()
                    .w_full()
                    .text_color(danger)
                    .child(note.clone())
                    .into_any_element()
            }))
            .child(div().h_px().bg(palette.border))
            .child(self.render_main(doc, page, palette, window, cx))
    }

    fn render_tools(
        &self,
        doc: &Doc,
        page: &Page,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self
            .history
            .as_ref()
            .is_some_and(|history| history.key == doc.key);
        let more = Self::doc_menu(doc.key.clone(), cx);
        let lock = motion::presence(
            SharedString::from(format!("kg-lock/{}", doc.key)),
            self.archived(&doc.key).then_some(()),
            window,
            cx,
        );
        let muted = palette.muted;

        h_flex()
            .flex_none()
            .gap_0p5()
            .items_center()
            .child(motion::slot(lock, |_| {
                div()
                    .px_1()
                    .text_color(muted)
                    .child(Icon::new(IconName::Lock).xsmall())
                    .into_any_element()
            }))
            .child(self.render_toc(page, window, cx))
            .child(
                div()
                    .relative()
                    .rounded_lg()
                    .child(motion::highlight("kg-history-on", open, palette.selected))
                    .child(
                        Button::new("kg-history")
                            .ghost()
                            .small()
                            .touch()
                            .icon(Icon::new(IconName::RotateCcwClock))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_history(cx))),
                    ),
            )
            .child(
                Button::new("kg-more")
                    .ghost()
                    .small()
                    .touch()
                    .icon(Icon::new(IconName::Ellipsis))
                    .cursor_pointer()
                    .dropdown(Anchor::TopRight, more),
            )
    }

    fn render_properties(
        &self,
        doc: &Doc,
        page: &Page,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let tags = motion::presence_list(
            SharedString::from(format!("kg-tags/{}", doc.key)),
            page.tags
                .iter()
                .map(|tag| (tag.clone(), tag.clone()))
                .collect(),
            window,
            cx,
        );
        let links = motion::presence_list(
            SharedString::from(format!("kg-links/{}", doc.key)),
            page.links
                .iter()
                .map(|link| ((link.to.clone(), link.rel.clone()), link.clone()))
                .collect(),
            window,
            cx,
        );
        let backlinks = self.backlinks(doc);
        let linked = motion::presence(
            SharedString::from(format!("kg-backlinks/{}", doc.key)),
            (!backlinks.is_empty()).then_some(()),
            window,
            cx,
        );

        let tag_row = h_flex()
            .flex_wrap()
            .gap_1()
            .children(tags.iter().map(|phase| {
                let tag = phase.value.clone();
                let chip = removable(
                    SharedString::from(format!("kg-tag/{tag}")),
                    div().child(SharedString::from(tag.clone())),
                    cx.listener(move |this, _, _, cx| this.remove_tag(&tag, cx)),
                    palette,
                    window,
                    cx,
                );
                motion::show(phase, chip).into_any_element()
            }))
            .child(
                menu::editable(&page.tag)
                    .flex_1()
                    .min_w(rems(5.))
                    .child(inline(&page.tag)),
            );
        let link_row = h_flex()
            .flex_wrap()
            .gap_1()
            .children(links.iter().map(|phase| {
                let link = phase.value.clone();
                let chip = self.link_chip(&link, true, palette, window, cx);
                motion::show(phase, chip).into_any_element()
            }))
            .child(self.render_link_picker(doc, page, palette, cx));

        v_flex()
            .gap_1()
            .text_sm()
            .child(property(
                "Description",
                menu::editable(&page.description).child(inline(&page.description)),
                palette,
            ))
            .child(property("Tags", tag_row, palette))
            .child(property(
                "Scope",
                menu::editable(&page.scope).child(inline(&page.scope)),
                palette,
            ))
            .child(property("Links", link_row, palette))
            .child(motion::band(linked, |_| {
                property(
                    "Linked from",
                    h_flex().flex_wrap().gap_1().children(
                        backlinks
                            .iter()
                            .map(|link| self.link_chip(link, false, palette, window, cx)),
                    ),
                    palette,
                )
                .into_any_element()
            }))
            .child(property(
                "Created",
                self.render_stamp(Stamp::Created, doc, page, palette, window, cx),
                palette,
            ))
            .child(property(
                "Updated",
                self.render_stamp(Stamp::Updated, doc, page, palette, window, cx),
                palette,
            ))
    }

    fn render_stamp(
        &self,
        stamp: Stamp,
        doc: &Doc,
        page: &Page,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (name, at, by) = match stamp {
            Stamp::Created => ("created", &doc.created, doc.created_by.as_ref()),
            Stamp::Updated => ("updated", &doc.updated, doc.updated_by.as_ref()),
        };
        let editing = page.dating == Some(stamp);
        let phases = motion::presence(
            SharedString::from(format!("kg-stamp/{name}")),
            Some(editing),
            window,
            cx,
        );
        let label = SharedString::from(ago(at));
        let input = page.stamp.clone();
        let time = motion::slot(phases, |editing| {
            if *editing {
                menu::editable(&input)
                    .w(rems(12.5))
                    .child(inline(&input))
                    .into_any_element()
            } else {
                div()
                    .id(SharedString::from(format!("kg-stamp-label/{name}")))
                    .cursor_pointer()
                    .child(label.clone())
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.edit_stamp(stamp, window, cx)),
                    )
                    .into_any_element()
            }
        });

        h_flex()
            .h_5()
            .gap_3()
            .child(time)
            .children(by.map(|actor| author(actor, palette)))
    }

    fn link_chip(
        &self,
        link: &Link,
        owned: bool,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let to = link.to.clone();
        let known = self.doc(&link.to).is_some();
        let key = format!("{}/{}/{owned}", link.to, link.rel);
        let label = h_flex()
            .id(SharedString::from(format!("kg-link-label/{key}")))
            .gap_1()
            .child(
                div()
                    .text_color(palette.muted)
                    .child(SharedString::from(link.rel.clone())),
            )
            .child(SharedString::from(self.title_of(&link.to)))
            .when(known, |label| {
                label
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.follow(&to, cx)))
            });

        if owned {
            let link = link.clone();
            removable(
                SharedString::from(format!("kg-link/{key}")),
                label,
                cx.listener(move |this, _, _, cx| this.remove_link(&link, cx)),
                palette,
                window,
                cx,
            )
        } else {
            chip(palette).child(label).into_any_element()
        }
    }

    fn render_link_picker(
        &self,
        doc: &Doc,
        page: &Page,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let view = cx.entity();
        let find = page.find.clone();
        let own = doc.id.clone();
        let linked: Vec<String> = page.links.iter().map(|link| link.to.clone()).collect();
        let muted = palette.muted;
        let hover = palette.hover;
        let matches = {
            let view = view.clone();
            let find = find.clone();
            move |cx: &App| -> Vec<(String, String)> {
                let query = find.read(cx).value().trim().to_lowercase();
                view.read(cx)
                    .vault
                    .docs
                    .iter()
                    .filter(|other| other.id != own && !linked.contains(&other.id))
                    .filter(|other| other.title.to_lowercase().contains(&query))
                    .take(FOUND)
                    .map(|other| (other.id.clone(), other.title.clone()))
                    .collect()
            }
        };
        let matches = std::rc::Rc::new(matches);
        let pick = {
            let view = view.clone();
            move |id: String, close: &Close, window: &mut Window, cx: &mut App| {
                close(window, cx);
                view.update(cx, |this, cx| this.add_link(id, cx));
            }
        };
        let pick = std::rc::Rc::new(pick);

        let opened = {
            let find = find.clone();
            move |window: &mut Window, cx: &mut App| {
                find.update(cx, |input, cx| input.set_value("", window, cx));
                let find = find.clone();
                window.defer(cx, move |window, cx| {
                    find.update(cx, |input, cx| input.focus(window, cx));
                });
            }
        };
        let keys = {
            let matches = matches.clone();
            let pick = pick.clone();
            move |event: &KeyDownEvent, close: &Close, window: &mut Window, cx: &mut App| {
                if event.keystroke.key != "enter" {
                    return false;
                }
                if let Some((id, _)) = matches(cx).into_iter().next() {
                    pick(id, close, window, cx);
                }
                true
            }
        };
        let content = move |close: &Close, window: &mut Window, cx: &mut App| {
            let found = matches(cx);
            let empty =
                motion::presence("kg-pick-empty", found.is_empty().then_some(()), window, cx);
            let found = motion::presence_list(
                "kg-pick-rows",
                found.into_iter().map(|row| (row.0.clone(), row)).collect(),
                window,
                cx,
            );
            let rows: Vec<_> = found
                .iter()
                .map(|phase| {
                    let (id, title) = phase.value.clone();
                    let pick = pick.clone();
                    let close = close.clone();
                    let key = SharedString::from(format!("kg-pick/{id}"));
                    let row = h_flex()
                        .id(key.clone())
                        .h_8()
                        .px_2()
                        .rounded_md()
                        .cursor_pointer()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(SharedString::from(title)),
                        )
                        .on_click(move |_, window, cx| pick(id.clone(), &close, window, cx));
                    let row = motion::hovered(
                        SharedString::from(format!("{key}/hover")),
                        row,
                        window,
                        cx,
                        move |row, t| row.bg(hover.opacity(t)),
                    );
                    motion::row(phase, row)
                })
                .collect();

            v_flex()
                .w(px(260.))
                .p_1()
                .gap_0p5()
                .popover_style(cx)
                .text_sm()
                .text_color(cx.theme().popover_foreground)
                .child(
                    h_flex()
                        .h_8()
                        .px_2()
                        .gap_2()
                        .child(Icon::new(IconName::Search).size_3p5().text_color(muted))
                        .child(inline(&find)),
                )
                .children(rows)
                .child(motion::band(empty, |_| {
                    div()
                        .h_8()
                        .px_2()
                        .pt_1p5()
                        .text_color(muted)
                        .child("No results")
                        .into_any_element()
                }))
                .into_any_element()
        };

        Pop::new(
            "kg-link-pop",
            Button::new("kg-add-link")
                .ghost()
                .xsmall()
                .icon(Icon::new(IconName::Plus))
                .cursor_pointer(),
            |trigger| {
                (
                    Anchor::TopLeft,
                    point(trigger.left(), trigger.bottom() + px(4.)),
                )
            },
            content,
        )
        .keys(keys)
        .opened(opened)
    }
}

#[derive(Clone, PartialEq)]
enum Sheet {
    Note(String),
    Empty(&'static str),
}

pub(super) struct Still {
    id: String,
    key: String,
    title: String,
    description: String,
    tags: Vec<String>,
    scope: String,
    links: Vec<Link>,
    created: String,
    updated: String,
    blocks: Vec<(u64, String, bool)>,
}

impl Still {
    fn capture(doc: &Doc, page: &Page, cx: &App) -> Self {
        let value = |state: &Entity<InputState>| state.read(cx).value().to_string();
        let blocks = page
            .body
            .blocks
            .iter()
            .enumerate()
            .map(|(index, block)| {
                let loose = index > 0 && page.body.blocks[index - 1].gap.contains("\n\n");
                (block.id, block.text.clone(), loose)
            })
            .collect();
        let title = page.title.read(cx).value().to_string();

        Self {
            id: doc.id.clone(),
            key: doc.key.clone(),
            title: if title.trim().is_empty() {
                doc.title.clone()
            } else {
                title
            },
            description: value(&page.description),
            tags: page.tags.clone(),
            scope: value(&page.scope),
            links: page.links.clone(),
            created: doc.created.clone(),
            updated: doc.updated.clone(),
            blocks,
        }
    }
}

pub(super) fn fingerprint(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);

    hasher.finish()
}

fn inline(state: &Entity<InputState>) -> Input {
    Input::new(state)
        .appearance(false)
        .xsmall()
        .px_0()
        .text_sm()
}

fn removable(
    id: SharedString,
    content: impl IntoElement,
    remove: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    palette: &Palette,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (hover, track) = motion::hovering(id.clone(), window, cx);

    chip(palette)
        .id(id.clone())
        .gap_1()
        .on_hover(track)
        .child(content)
        .child(
            div()
                .id(SharedString::from(format!("{id}/remove")))
                .flex()
                .text_color(palette.muted)
                .cursor_pointer()
                .child(Icon::new(IconName::X).size_3())
                .on_click(remove)
                .with_spring(
                    SharedString::from(format!("{id}/reveal")),
                    motion::spring(hover),
                    |remove, phase| remove.opacity(phase.0.clamp(0., 1.)),
                ),
        )
        .into_any_element()
}

pub(super) fn author(actor: &Actor, palette: &Palette) -> Div {
    let mark = match actor {
        Actor::Human { .. } => Icon::new(IconName::User)
            .flex_none()
            .text_color(palette.muted),
        Actor::Agent { harness, .. } => agents::mark(harness, palette),
    };

    h_flex()
        .gap_1p5()
        .text_color(palette.muted)
        .child(mark.size_3p5())
        .child(SharedString::from(actor.label()))
}

pub(super) fn ago(stamp: &str) -> String {
    let Ok(at) = stamp.parse::<jiff::Timestamp>() else {
        return stamp.to_owned();
    };
    let seconds = jiff::Timestamp::now().duration_since(at).as_secs();

    match seconds {
        ..60 => "Just now".to_owned(),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86_400 => format!("{}h ago", seconds / 3600),
        86_400..604_800 => format!("{}d ago", seconds / 86_400),
        _ => at
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%b %-d, %Y")
            .to_string(),
    }
}

fn property(label: &'static str, value: impl IntoElement, palette: &Palette) -> Div {
    h_flex()
        .min_h_7()
        .gap_4()
        .items_center()
        .child(
            div()
                .flex_none()
                .w(rems(6.5))
                .text_color(palette.muted)
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(value))
}

fn chip(palette: &Palette) -> Div {
    h_flex()
        .px_2()
        .py_0p5()
        .rounded_md()
        .bg(palette.raised)
        .text_xs()
}
