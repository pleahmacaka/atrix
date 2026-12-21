use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::{Icon, StyledExt, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, Pixels, Rems, SharedString, StyleRefinement, WeakEntity,
    Window, div, px, rems,
};

use super::super::panes::DraggedSession;
use super::super::{MOBILE, Workspace};
use super::{Bundle, Row, session_menu};
use crate::menu;
use crate::motion;
use crate::settings::{Group, Settings};
use crate::style::Palette;

#[derive(Clone)]
pub(in crate::workspace) struct Cells {
    pub(super) list: Shelf,
    pub(super) pinned: Shelf,
    stirred: Rc<Cell<bool>>,
}

impl Default for Cells {
    fn default() -> Self {
        let stirred = Rc::<Cell<bool>>::default();

        Self {
            list: Shelf::new(&stirred),
            pinned: Shelf::new(&stirred),
            stirred,
        }
    }
}

impl Cells {
    pub(in crate::workspace) fn stirred(&self) -> bool {
        self.stirred.replace(false)
    }
}

#[derive(Clone)]
pub(super) struct Shelf {
    rows: Rc<RefCell<HashMap<SharedString, Entity<RowView>>>>,
    stirred: Rc<Cell<bool>>,
}

impl Shelf {
    fn new(stirred: &Rc<Cell<bool>>) -> Self {
        Self {
            rows: Rc::default(),
            stirred: stirred.clone(),
        }
    }

    pub(super) fn cell(
        &self,
        key: &SharedString,
        rows: &Rc<Vec<Row>>,
        index: usize,
        view: &WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let known = self.rows.borrow().get(key).cloned();
        let (cell, changed) = match known {
            Some(cell) => {
                let changed = cell.update(cx, |cell, _| cell.place(rows, index));
                (cell, changed)
            }
            None => {
                let cell = cx.new(|_| RowView {
                    key: key.clone(),
                    rows: rows.clone(),
                    index,
                    view: view.clone(),
                });
                let stirred = self.stirred.clone();
                cx.observe(&cell, move |_, _| stirred.set(true)).detach();
                self.rows.borrow_mut().insert(key.clone(), cell.clone());
                (cell, true)
            }
        };

        let Some(row) = rows.get(index).filter(|_| !changed) else {
            return cell.into_any_element();
        };
        let compact = compact(cx);
        let height = line(row, compact).to_pixels(window.rem_size()) + gap(compact) * 2.;

        cell.cached(StyleRefinement::default().w_full().h(height))
            .into_any_element()
    }

    pub(super) fn prune<'a>(&self, keys: impl ExactSizeIterator<Item = &'a SharedString>) {
        let mut cells = self.rows.borrow_mut();
        if cells.len() <= keys.len() * 2 + 32 {
            return;
        }
        let keep: HashSet<&SharedString> = keys.collect();
        cells.retain(|key, _| keep.contains(key));
    }
}

struct RowView {
    key: SharedString,
    rows: Rc<Vec<Row>>,
    index: usize,
    view: WeakEntity<Workspace>,
}

impl RowView {
    fn place(&mut self, rows: &Rc<Vec<Row>>, index: usize) -> bool {
        let changed = !Rc::ptr_eq(&self.rows, rows) || self.index != index;
        self.rows = rows.clone();
        self.index = index;

        changed
    }
}

impl Render for RowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(row) = self.rows.get(self.index) else {
            return div().into_any_element();
        };
        let palette = Palette::of(cx);

        render_row(&self.key, row, &palette, &self.view, window, cx).into_any_element()
    }
}

fn compact(cx: &App) -> bool {
    Settings::get(cx).compact && !MOBILE
}

fn gap(compact: bool) -> Pixels {
    if compact { px(1.) } else { px(2.) }
}

fn line(row: &Row, compact: bool) -> Rems {
    match row {
        _ if MOBILE => rems(3.),
        Row::Group { .. } if compact => rems(1.5),
        Row::Group { .. } => rems(1.75),
        _ if compact => rems(1.75),
        _ => rems(2.),
    }
}

fn render_row(
    key: &SharedString,
    row: &Row,
    palette: &Palette,
    view: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let compact = compact(cx);

    let bundle = match row {
        Row::Session { bundle, .. } => *bundle,
        _ => None,
    };
    let level = motion::presence(
        SharedString::from(format!("bundle/{key}")),
        bundle,
        window,
        cx,
    )
    .first()
    .map_or(0., |phase| phase.level);
    let edge = palette.border.opacity(level);
    let ends = bundle.unwrap_or(Bundle {
        first: true,
        last: true,
    });

    let frame = div()
        .absolute()
        .inset_0()
        .border_x_1()
        .border_color(edge)
        .when(ends.first, |frame| frame.border_t_1().rounded_t_xl())
        .when(ends.last, |frame| frame.border_b_1().rounded_b_xl());

    div()
        .w_full()
        .relative()
        .py(gap(compact))
        .child(frame)
        .child(row_content(key, row, compact, palette, view, window, cx))
}

fn row_content(
    key: &SharedString,
    row: &Row,
    compact: bool,
    palette: &Palette,
    view: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let height = line(row, compact);
    let (muted, text, hover) = (palette.muted, palette.text, palette.hover);
    let hover_id = SharedString::from(format!("hover/{key}"));
    let menu_id = SharedString::from(format!("menu/{key}"));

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
            let names = motion::presence(
                SharedString::from(format!("name/{key}")),
                Some(name.clone()),
                window,
                cx,
            );
            let header = h_flex()
                .id(key.clone())
                .w_full()
                .h(height)
                .px_2()
                .gap_2()
                .rounded_lg()
                .text_xs()
                .text_color(muted)
                .child((**icon).clone().size_3p5())
                .child(div().flex_1().min_w_0().child(motion::band(names, |name| {
                    div().truncate().child(name.clone()).into_any_element()
                })))
                .child(motion::chevron(
                    SharedString::from(format!("chevron/{id}")),
                    !*collapsed,
                ))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    let toggled = toggled.clone();
                    let _ = view.update(cx, |this, cx| {
                        if !this.collapsed.remove(&toggled) {
                            this.collapsed.insert(toggled);
                        }
                        cx.notify();
                    });
                });
            let header = motion::hovered(hover_id, header, window, cx, move |header, t| {
                header.text_color(motion::mix(muted, text, t))
            });

            div()
                .id(menu_id)
                .child(header)
                .context_menu(move |popup, _, _| match &link {
                    Some(link) => {
                        popup.item(menu::copy("Copy device link", IconName::Link, link.clone()))
                    }
                    None => popup,
                })
                .into_any_element()
        }
        Row::Date(label) => h_flex()
            .id(key.clone())
            .w_full()
            .h(height)
            .when(MOBILE, |row| row.text_base())
            .px_2p5()
            .items_center()
            .text_xs()
            .font_medium()
            .text_color(muted)
            .child(div().min_w_0().truncate().child(label.clone()))
            .into_any_element(),
        Row::Note(note) => h_flex()
            .id(key.clone())
            .w_full()
            .h(height)
            .when(MOBILE, |row| row.gap_3().text_base())
            .px_2()
            .text_sm()
            .text_color(muted)
            .child(div().min_w_0().truncate().child(note.clone()))
            .into_any_element(),
        Row::Session {
            device,
            entry,
            local,
            pinned,
            selected,
            unread,
            ..
        } => {
            let picked = entry.clone();
            let pick = SharedString::from(format!("pick/{}/{}", entry.harness, entry.id));
            let device = *device;
            let local = *local;
            let pinned = *pinned;
            let click_view = view.clone();
            let menu_view = view.clone();
            let menu_entry = entry.clone();
            let bright = *selected || *unread;
            let lit = motion::presence(
                SharedString::from(format!("lit/{key}")),
                Some(bright),
                window,
                cx,
            )
            .last()
            .map_or(1., |phase| phase.level);
            let lit = if bright { lit } else { 1. - lit };
            let dots = motion::presence(
                SharedString::from(format!("dot/{key}")),
                unread.then_some(()),
                window,
                cx,
            );
            let running = entry.open || entry.live;
            let live = motion::presence(
                SharedString::from(format!("live/{key}")),
                running.then_some(()),
                window,
                cx,
            );
            let dot = palette.unread;
            let live_dot = palette.live;
            let grouped_harness = Settings::get(cx).group == Group::Harness;
            let harness = crate::assets::logo(&entry.harness)
                .map_or_else(|| Icon::new(IconName::Bot), |path| Icon::empty().path(path));
            let has_indicators = !live.is_empty() || !dots.is_empty();
            let live_slot = (!live.is_empty()).then(|| {
                motion::slot(live, move |_| {
                    div()
                        .size_1p5()
                        .rounded_full()
                        .bg(live_dot)
                        .into_any_element()
                })
                .flex_none()
            });
            let unread_slot = (!dots.is_empty()).then(|| {
                motion::slot(dots, move |_| {
                    div().size_1p5().rounded_full().bg(dot).into_any_element()
                })
                .flex_none()
            });
            let indicators = h_flex()
                .flex_none()
                .items_center()
                .gap_1p5()
                .children(live_slot)
                .children(unread_slot);
            let row = h_flex()
                .id(key.clone())
                .w_full()
                .gap_2()
                .px_2p5()
                .h(height)
                .when(MOBILE, |row| row.gap_3().text_base())
                .rounded_lg()
                .text_sm()
                .child(motion::highlight(pick, *selected, palette.selected))
                .when(!grouped_harness, |row| {
                    row.child(harness.size_3p5().text_color(muted))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(*unread, |title| title.font_semibold())
                        .child(SharedString::from(entry.label())),
                )
                .when(has_indicators, |row| row.child(indicators))
                .cursor_pointer()
                .on_click(move |event, window, cx| {
                    let picked = picked.clone();
                    let pin = event.click_count() >= 2;
                    let _ = click_view.update(cx, |this, cx| {
                        this.select(device, picked, window, cx);
                        if pin {
                            this.pin_active(cx);
                        }
                    });
                })
                .when(!MOBILE, |row| {
                    row.on_drag(
                        DraggedSession {
                            device,
                            entry: entry.clone(),
                        },
                        |drag, _, _, cx| cx.new(|_| drag.clone()),
                    )
                });
            let row = motion::hovered(hover_id, row, window, cx, move |row, t| {
                row.bg(hover.opacity(t)).text_color(motion::mix(
                    motion::mix(muted, text, lit),
                    text,
                    t,
                ))
            });

            div()
                .id(menu_id)
                .child(row)
                .context_menu(move |popup, _, _| {
                    session_menu(popup, device, local, pinned, &menu_entry, &menu_view)
                })
                .into_any_element()
        }
    }
}
