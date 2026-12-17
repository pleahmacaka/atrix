use gpui_kit::assets::IconName;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::{Icon, StyledExt, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, SharedString, WeakEntity, Window, div};

use super::super::panes::DraggedSession;
use super::super::{MOBILE, Workspace};
use super::{Row, session_menu};
use crate::menu;
use crate::motion;
use crate::settings::{Group, Settings};
use crate::style::Palette;

pub(super) fn row_content(
    key: &SharedString,
    row: &Row,
    compact: bool,
    palette: &Palette,
    view: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> AnyElement {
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
                .h_7()
                .when(compact, |row| row.h_6())
                .when(MOBILE, |row| row.h_12())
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
            .h_8()
            .when(compact, |row| row.h_7())
            .when(MOBILE, |row| row.h_12().text_base())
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
            .h_8()
            .when(compact, |row| row.h_7())
            .when(MOBILE, |row| row.h_12().gap_3().text_base())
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
                .h_8()
                .when(compact, |row| row.h_7())
                .when(MOBILE, |row| row.h_12().gap_3().text_base())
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
