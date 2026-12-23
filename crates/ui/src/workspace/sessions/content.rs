use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::{Icon, StyledExt, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, Pixels, Rems, SharedString, WeakEntity, Window, div,
    rems,
};

use super::super::panes::DraggedSession;
use super::super::{MOBILE, Workspace, line};
use super::{Bundle, Row, session_menu};
use crate::motion;
use crate::settings::{Group, Settings};
use crate::style::Palette;

#[derive(Clone, Default)]
pub(in crate::workspace) struct Cells {
    pub(super) list: Shelf,
    pub(super) pinned: Shelf,
}

#[derive(Clone, Default)]
pub(super) struct Shelf {
    rows: Rc<RefCell<HashMap<SharedString, Entity<RowView>>>>,
}

impl Shelf {
    // never `.cached()` a row: the sidebar is cached too, and gpui panics on a nested cache that skipped a frame
    pub(super) fn cell(
        &self,
        key: &SharedString,
        rows: &Rc<Vec<Row>>,
        index: usize,
        view: &WeakEntity<Workspace>,
        cx: &mut App,
    ) -> AnyElement {
        let known = self.rows.borrow().get(key).cloned();
        let cell = match known {
            Some(cell) => {
                cell.update(cx, |cell, _| cell.place(rows, index));
                cell
            }
            None => {
                let cell = cx.new(|_| RowView {
                    key: key.clone(),
                    rows: rows.clone(),
                    index,
                    view: view.clone(),
                });
                self.rows.borrow_mut().insert(key.clone(), cell.clone());
                cell
            }
        };

        cell.into_any_element()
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
    fn place(&mut self, rows: &Rc<Vec<Row>>, index: usize) {
        self.rows = rows.clone();
        self.index = index;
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

pub(super) fn height(row: &Row, window: &Window, cx: &App) -> Pixels {
    tall(row, cx).to_pixels(window.rem_size()) + line::margin(cx) * 2.
}

fn tall(row: &Row, cx: &App) -> Rems {
    let full = line::height(cx);

    match row {
        Row::Group { .. } if !MOBILE => rems(full.0 - 0.25),
        _ => full,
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
        .py(line::margin(cx))
        .child(frame)
        .child(row_content(key, row, palette, view, window, cx))
}

fn row_content(
    key: &SharedString,
    row: &Row,
    palette: &Palette,
    view: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let height = tall(row, cx);
    let (muted, text, hover) = (palette.muted, palette.text, palette.hover);
    let hover_id = SharedString::from(format!("hover/{key}"));
    let menu_id = SharedString::from(format!("menu/{key}"));

    match row {
        Row::Group {
            icon,
            name,
            id,
            collapsed,
            offline,
        } => {
            let offline = motion::presence(
                SharedString::from(format!("offline/{key}")),
                Some(*offline),
                window,
                cx,
            );
            let toggled = id.clone();
            let view = view.clone();
            let names = motion::presence(
                SharedString::from(format!("name/{key}")),
                Some(name.clone()),
                window,
                cx,
            );
            let header = line::columns(h_flex().id(key.clone()))
                .w_full()
                .h(height)
                .rounded_lg()
                .text_xs()
                .text_color(muted)
                .child(line::icon(motion::slot(offline, |offline| {
                    let icon = if *offline {
                        Icon::new(IconName::MonitorOff)
                    } else {
                        (**icon).clone()
                    };
                    icon.size_3p5().into_any_element()
                })))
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

            motion::hovered(hover_id, header, window, cx, move |header, t| {
                header.text_color(motion::mix(muted, text, t))
            })
            .into_any_element()
        }
        Row::Date(label) => h_flex()
            .id(key.clone())
            .w_full()
            .h(height)
            .items_center()
            .child(line::heading(label.clone(), palette))
            .into_any_element(),
        Row::Note(note) => line::inset(h_flex().id(key.clone()))
            .w_full()
            .h(height)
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
            let harness = crate::agents::glyph(&entry.harness);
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
            let row = line::columns(h_flex().id(key.clone()))
                .w_full()
                .h(height)
                .rounded_lg()
                .text_sm()
                .child(motion::highlight(pick, *selected, palette.selected))
                .when(!grouped_harness, |row| {
                    row.child(line::icon(harness.size_3p5().text_color(muted)))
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
