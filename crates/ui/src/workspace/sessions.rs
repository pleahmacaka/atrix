use std::collections::HashSet;
use std::rc::Rc;

use atrix_client::{Remote, SessionEntry};
use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnimationExt, AnyElement, Context, Div, Hsla, MouseButton, SharedString, Stateful,
    WeakEntity, Window, div, px, relative, uniform_list,
};

use super::devices::{Device, Listing};
use super::panes::DraggedSession;
use super::{MOBILE, Page, Workspace};
use crate::autoscroll::Autoscroll;
use crate::menu::{self, Dropdown};
use crate::settings::{Group, Settings, Show};
use crate::style::{Palette, badge};
use crate::touch::Touch;
use crate::{motion, smooth, spawn};

#[derive(PartialEq)]
pub(super) struct RowsKey {
    devices: Vec<(Remote, bool, Listing)>,
    selected: Option<(String, String, String)>,
    show: Show,
    group: Group,
    seen: u64,
    collapsed: HashSet<String>,
    split: Vec<String>,
}

pub(super) type Rows = (Rc<Vec<Row>>, Rc<Vec<Row>>);

type Placed = (SharedString, Rc<Vec<Row>>, usize);

pub(super) enum Row {
    Group {
        icon: Box<Icon>,
        name: SharedString,
        link: Option<String>,
        id: String,
        collapsed: bool,
    },
    Note(SharedString),
    Session {
        key: SharedString,
        device: usize,
        entry: SessionEntry,
        local: bool,
        pinned: bool,
        selected: bool,
        unread: bool,
        bundle: Option<Bundle>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Bundle {
    first: bool,
    last: bool,
}

impl Workspace {
    // every animation frame re-renders the workspace, and rebuilding thousands of rows costs the frame budget
    fn rows(&self, cx: &Context<Self>) -> Rows {
        let settings = Settings::get(cx);
        let key = RowsKey {
            devices: (self.devices.iter().enumerate())
                .map(|(index, device)| {
                    (
                        device.remote.clone(),
                        self.visible(index),
                        device.listing.clone(),
                    )
                })
                .collect(),
            selected: match &self.page {
                Page::Chat(chat) => Some(chat.read(cx).key()),
                _ => None,
            },
            show: settings.show,
            group: settings.group,
            seen: self.seen.revision(),
            collapsed: self.collapsed.clone(),
            split: self.split_keys(cx),
        };

        let mut cache = self.rows.borrow_mut();
        if let Some((known, rows)) = cache.as_ref()
            && *known == key
        {
            return rows.clone();
        }
        let rows = self.build_rows(key.selected.clone(), &key.split, cx);
        *cache = Some((key, rows.clone()));

        rows
    }

    fn build_rows(
        &self,
        selected: Option<(String, String, String)>,
        split: &[String],
        cx: &Context<Self>,
    ) -> Rows {
        let settings = Settings::get(cx);
        let pinned = self.seen.pinned();
        let session = |index: usize, device: &Device, entry: &SessionEntry| {
            let key = (
                device.remote.id.to_string(),
                entry.harness.clone(),
                entry.id.clone(),
            );
            let text = key_text(&key);
            let selected = selected.as_ref() == Some(&key);
            Row::Session {
                device: index,
                entry: entry.clone(),
                local: device.remote.local.is_some(),
                pinned: pinned.contains(&text),
                selected,
                unread: !selected && self.seen.unread(&text, entry.updated_at.as_deref()),
                key: text.into(),
                bundle: None,
            }
        };
        let shown = |text: &str, entry: &SessionEntry| match settings.show {
            Show::All => true,
            Show::Active => entry.open || entry.live,
            Show::Unread => self.seen.unread(text, entry.updated_at.as_deref()),
        };

        let mut tops = Vec::new();
        let mut listed = Vec::new();
        for (index, device) in self.devices.iter().enumerate() {
            let Listing::Ready(sessions) = &device.listing else {
                continue;
            };
            if !self.visible(index) {
                continue;
            }
            let id = device.remote.id.to_string();
            for entry in sessions
                .iter()
                .filter(|entry| !super::channels::is_channel(entry, cx))
            {
                let text = key_text(&(id.clone(), entry.harness.clone(), entry.id.clone()));
                match pinned.iter().position(|key| *key == text) {
                    Some(at) => tops.push((at, session(index, device, entry))),
                    None if shown(&text, entry) => listed.push((index, device, entry)),
                    None => {}
                }
            }
        }
        tops.sort_by_key(|(at, _)| *at);
        let tops = tops.into_iter().map(|(_, row)| row).collect();

        let mut rows = Vec::new();
        let header = |rows: &mut Vec<Row>, icon: Icon, name: String, link, id: String| {
            let collapsed = self.collapsed.contains(&id);
            rows.push(Row::Group {
                icon: Box::new(icon),
                name: name.into(),
                link,
                id,
                collapsed,
            });
            collapsed
        };

        match settings.group {
            Group::Device => {
                let visible: Vec<usize> = (0..self.devices.len())
                    .filter(|&index| self.visible(index))
                    .collect();
                let headed = visible.len() > 1;
                for index in visible {
                    let device = &self.devices[index];
                    let collapsed = headed
                        && header(
                            &mut rows,
                            Icon::new(IconName::Monitor),
                            device.remote.name.clone(),
                            Some(device.remote.link()),
                            device.remote.id.to_string(),
                        );
                    if collapsed {
                        continue;
                    }
                    match &device.listing {
                        Listing::Loading => rows.push(Row::Note("Loading sessions".into())),
                        Listing::Failed(message) => rows.push(Row::Note(message.clone())),
                        Listing::Ready(_) => {
                            let before = rows.len();
                            rows.extend(
                                listed
                                    .iter()
                                    .filter(|(owner, ..)| *owner == index)
                                    .map(|(index, device, entry)| session(*index, device, entry)),
                            );
                            if rows.len() == before {
                                rows.push(Row::Note("No sessions".into()));
                            }
                        }
                    }
                }
            }
            Group::Folder | Group::Harness => {
                listed.sort_by(|a, b| b.2.updated_at.cmp(&a.2.updated_at));
                let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
                for (at, (_, _, entry)) in listed.iter().enumerate() {
                    let name = match settings.group {
                        Group::Folder => entry.folder(),
                        _ => entry.harness.clone(),
                    };
                    match groups.iter_mut().find(|(known, _)| *known == name) {
                        Some((_, members)) => members.push(at),
                        None => groups.push((name, vec![at])),
                    }
                }
                for (name, members) in groups {
                    let (icon, id) = match settings.group {
                        Group::Folder => (Icon::new(IconName::Folder), format!("folder:{name}")),
                        _ => (
                            crate::assets::logo(&name).map_or_else(
                                || Icon::new(IconName::Bot),
                                |path| Icon::empty().path(path),
                            ),
                            format!("harness:{name}"),
                        ),
                    };
                    if header(&mut rows, icon, name, None, id) {
                        continue;
                    }
                    rows.extend(members.into_iter().map(|at| {
                        let (index, device, entry) = listed[at];
                        session(index, device, entry)
                    }));
                }
            }
            Group::None => {
                listed.sort_by(|a, b| b.2.updated_at.cmp(&a.2.updated_at));
                rows.extend(
                    listed
                        .iter()
                        .map(|(index, device, entry)| session(*index, device, entry)),
                );
            }
        }

        if rows.is_empty() {
            let loading = self
                .devices
                .iter()
                .any(|device| matches!(device.listing, Listing::Loading));
            rows.push(Row::Note(
                if loading {
                    "Loading sessions"
                } else {
                    "No sessions"
                }
                .into(),
            ));
        }

        bundle(&mut rows, split);

        (Rc::new(tops), Rc::new(rows))
    }

    pub(super) fn listed_sessions(&self, cx: &Context<Self>) -> Vec<(usize, SessionEntry)> {
        let (tops, rows) = self.rows(cx);

        tops.iter()
            .chain(rows.iter())
            .filter_map(|row| match row {
                Row::Session { device, entry, .. } => Some((*device, entry.clone())),
                _ => None,
            })
            .collect()
    }

    pub(super) fn jump(&mut self, nth: usize, window: &mut Window, cx: &mut Context<Self>) {
        if super::tabs::tabbed(cx) {
            self.jump_tab(nth, window, cx);
            return;
        }
        let Some((device, entry)) = self.listed_sessions(cx).into_iter().nth(nth) else {
            return;
        };

        self.select(device, entry, window, cx);
    }

    fn toggle_pin(&mut self, device: usize, entry: &SessionEntry, cx: &mut Context<Self>) {
        let Some(known) = self.devices.get(device) else {
            return;
        };

        let key = key_text(&(
            known.remote.id.to_string(),
            entry.harness.clone(),
            entry.id.clone(),
        ));
        self.seen.toggle_pin(key);
        cx.notify();
    }

    fn close_session(&mut self, device: usize, entry: SessionEntry, cx: &mut Context<Self>) {
        let Some(remote) = self.devices.get(device).map(|known| known.remote.clone()) else {
            return;
        };

        let key = (
            remote.id.to_string(),
            entry.harness.clone(),
            entry.id.clone(),
        );
        if let Some(Listing::Ready(sessions)) =
            self.devices.get_mut(device).map(|known| &mut known.listing)
        {
            Rc::make_mut(sessions)
                .iter_mut()
                .filter(|known| known.harness == entry.harness && known.id == entry.id)
                .for_each(|known| {
                    known.open = false;
                    known.live = false;
                });
            cx.notify();
        }
        if let Some(chat) = self.pane_of(&key, cx) {
            chat.update(cx, |chat, cx| chat.close(cx));
            return;
        }

        let closed = spawn(cx, async move { remote.close(&entry).await });
        cx.spawn(async move |this, cx| {
            match closed.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => log::warn!("cannot close session: {error:#}"),
                Err(_) => return,
            }
            let _ = this.update(cx, |this, cx| this.refresh(cx));
        })
        .detach();
    }

    pub(super) fn render_pinned(
        &self,
        surface: Hsla,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let (tops, _) = self.rows(cx);
        let palette = Palette::of(cx);
        let view = cx.entity().downgrade();
        let pinned = motion::presence_list("pinned-rows", placed(&tops), window, cx);
        let section = motion::presence("pinned", (!tops.is_empty()).then_some(()), window, cx);
        let rows: Vec<AnyElement> = pinned
            .iter()
            .map(|phase| {
                let (key, rows, index) = &phase.value;
                let row = render_row(key, &rows[*index], &palette, &view, window, cx);
                motion::edge(div().child(motion::row(phase, row))).into_any_element()
            })
            .collect();

        let header = h_flex()
            .h_7()
            .when(MOBILE, |row| row.h_10())
            .px_2()
            .gap_2()
            .text_xs()
            .text_color(palette.muted)
            .child(Icon::new(IconName::Pin).size_3p5())
            .child("Pinned");
        let body = v_flex()
            .id("pinned")
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_1()
            .child(header)
            .children(rows);
        let body = smooth::region("pinned-scroll", body, window, cx).surface(surface);

        section.last().map(|phase| {
            motion::show(phase, body)
                .flex()
                .flex_col()
                .flex_none()
                .min_h_0()
                .max_h(relative(0.4))
        })
    }

    pub(super) fn render_list(
        &self,
        full: bool,
        surface: Hsla,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (_, rows) = self.rows(cx);
        let phases = Rc::new(motion::presence_list(
            "session-rows",
            placed(&rows),
            window,
            cx,
        ));
        let palette = Palette::of(cx);
        let view = cx.entity().downgrade();

        let list = uniform_list("sessions", phases.len(), move |range, window, cx| {
            range
                .map(|n| {
                    let phase = &phases[n];
                    let (key, rows, index) = &phase.value;
                    let row = render_row(key, &rows[*index], &palette, &view, window, cx);
                    motion::edge(motion::show(phase, row).w_full()).into_any_element()
                })
                .collect()
        })
        .track_scroll(&self.list)
        .size_full()
        .px_2()
        .when(full, |list| list.pb_20());
        let handle = self.list.0.borrow().base_handle.clone();
        let list = smooth::scroll("sessions-scroll", handle, list, window, cx).surface(surface);

        div()
            .id("sessions-frame")
            .flex_1()
            .min_h_0()
            .relative()
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, event: &gpui_kit::MouseDownEvent, _, cx| {
                    this.autoscroll = Some(Autoscroll::new(event.position));
                    cx.notify();
                }),
            )
            .child(list)
    }

    pub(super) fn sessions_header(&self, palette: &Palette, cx: &mut Context<Self>) -> Div {
        h_flex()
            .px_4()
            .pt_3()
            .pb_1()
            .justify_between()
            .items_center()
            .child(div().text_xs().text_color(palette.muted).child("Sessions"))
            .child(
                h_flex()
                    .gap_0p5()
                    .child(self.filter_menu("filter", true, cx))
                    .child(
                        Button::new("refresh")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::RefreshCw))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            )
    }

    pub(super) fn filter_menu(
        &self,
        id: &'static str,
        small: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let settings = Settings::get(cx);
        let (show, group) = (settings.show, settings.group);
        let view = cx.entity().downgrade();

        Button::new(id)
            .ghost()
            .when(small, |button| button.xsmall())
            .when(!small, Touch::touch)
            .icon(Icon::new(IconName::ListFilter))
            .selected(show != Show::All || group != Group::Device)
            .tooltip("Filter and group")
            .cursor_pointer()
            .dropdown(Anchor::TopRight, move |menu, _, _| {
                let set = |label: &'static str, checked: bool, edit: fn(&mut Settings)| {
                    let view = view.clone();
                    PopupMenuItem::new(label)
                        .checked(checked)
                        .on_click(move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| this.change(window, cx, edit));
                        })
                };

                menu.label("Show")
                    .item(set("All sessions", show == Show::All, |s| {
                        s.show = Show::All
                    }))
                    .item(set("Active only", show == Show::Active, |s| {
                        s.show = Show::Active
                    }))
                    .item(set("Unread only", show == Show::Unread, |s| {
                        s.show = Show::Unread
                    }))
                    .separator()
                    .label("Group by")
                    .item(set("Device", group == Group::Device, |s| {
                        s.group = Group::Device
                    }))
                    .item(set("Folder", group == Group::Folder, |s| {
                        s.group = Group::Folder
                    }))
                    .item(set("Harness", group == Group::Harness, |s| {
                        s.group = Group::Harness
                    }))
                    .item(set("None", group == Group::None, |s| s.group = Group::None))
            })
    }
}

fn placed(rows: &Rc<Vec<Row>>) -> Vec<(SharedString, Placed)> {
    let mut group = SharedString::default();

    rows.iter()
        .enumerate()
        .map(|(index, row)| {
            let key = match row {
                Row::Group { id, .. } => {
                    group = SharedString::from(format!("group/{id}"));
                    group.clone()
                }
                Row::Note(text) => SharedString::from(format!("note/{group}/{text}")),
                Row::Session { key, .. } => key.clone(),
            };

            (key.clone(), (key, rows.clone(), index))
        })
        .collect()
}

fn render_row(
    key: &SharedString,
    row: &Row,
    palette: &Palette,
    view: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Div {
    let compact = Settings::get(cx).compact && !MOBILE;
    let gap = if compact { px(1.) } else { px(2.) };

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
        .py(gap)
        .child(frame)
        .child(row_content(key, row, compact, palette, view, window, cx))
}

fn bundle(rows: &mut Vec<Row>, split: &[String]) {
    let member = |row: &Row| match row {
        Row::Session { key, .. } => split.iter().position(|wanted| wanted == key.as_ref()),
        _ => None,
    };
    let Some(at) = rows.iter().position(|row| member(row).is_some()) else {
        return;
    };

    let mut members = Vec::new();
    let mut rest = Vec::new();
    for row in rows.drain(..) {
        match member(&row) {
            Some(order) => members.push((order, row)),
            None => rest.push(row),
        }
    }
    members.sort_by_key(|(order, _)| *order);

    let count = members.len();
    let members = members.into_iter().enumerate().map(|(n, (_, mut row))| {
        if let Row::Session { bundle, .. } = &mut row
            && count > 1
        {
            *bundle = Some(Bundle {
                first: n == 0,
                last: n + 1 == count,
            });
        }
        row
    });
    rest.splice(at..at, members);
    *rows = rest;
}

fn row_content(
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
            let dot = palette.unread;
            let row = h_flex()
                .id(key.clone())
                .w_full()
                .gap_2p5()
                .px_2()
                .h_8()
                .when(compact, |row| row.h_7())
                .when(MOBILE, |row| row.h_12().gap_3().text_base())
                .rounded_lg()
                .text_sm()
                .child(motion::highlight(pick, *selected, palette.selected))
                .child(live_icon(key, entry, palette, window, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(*unread, |title| title.font_semibold())
                        .child(SharedString::from(entry.label())),
                )
                .children(
                    atrix_client::split(&entry.harness)
                        .1
                        .map(|profile| crate::agents::plan(profile.to_owned(), palette, cx)),
                )
                .when(!dots.is_empty(), |row| {
                    row.child(
                        motion::slot(dots, move |_| {
                            div().size_2().rounded_full().bg(dot).into_any_element()
                        })
                        .flex_none(),
                    )
                })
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

pub(super) fn key_text((device, harness, id): &(String, String, String)) -> String {
    format!("{device}/{harness}/{id}")
}

fn session_menu(
    popup: PopupMenu,
    device: usize,
    local: bool,
    pinned: bool,
    entry: &SessionEntry,
    view: &WeakEntity<Workspace>,
) -> PopupMenu {
    let folder = entry.cwd.clone();
    let pin_view = view.clone();
    let pin_entry = entry.clone();
    let popup = popup
        .item(
            PopupMenuItem::new(if pinned { "Unpin" } else { "Pin" })
                .icon(if pinned {
                    IconName::PinOff
                } else {
                    IconName::Pin
                })
                .on_click(move |_, _, cx| {
                    let _ = pin_view.update(cx, |this, cx| this.toggle_pin(device, &pin_entry, cx));
                }),
        )
        .when(local && entry.remote.is_none(), |popup| {
            popup.item(
                PopupMenuItem::new("Open folder")
                    .icon(IconName::FolderOpen)
                    .on_click(move |_, _, cx| cx.open_with_system(&folder)),
            )
        })
        .item(menu::copy(
            "Copy folder path",
            IconName::Copy,
            entry.remote.as_ref().map_or_else(
                || entry.cwd.display().to_string(),
                |workspace| format!("{}:{}", workspace.label(), workspace.root),
            ),
        ))
        .item(menu::copy(
            "Copy session ID",
            IconName::Hash,
            entry.id.clone(),
        ));

    if !entry.open {
        return popup;
    }

    let view = view.clone();
    let entry = entry.clone();
    popup.separator().item(
        PopupMenuItem::element(|_, _| {
            let danger = Palette::new(None).danger;
            h_flex()
                .gap_2()
                .text_color(danger)
                .child(Icon::new(IconName::Power).size_4().text_color(danger))
                .child("Close session")
        })
        .on_click(move |_, _, cx| {
            let entry = entry.clone();
            let _ = view.update(cx, |this, cx| this.close_session(device, entry, cx));
        }),
    )
}

pub(super) fn live_icon(
    key: &str,
    entry: &SessionEntry,
    palette: &Palette,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Div {
    let running = entry.open || entry.live;
    let dots = motion::presence(
        SharedString::from(format!("live/{key}")),
        running.then_some(()),
        window,
        cx,
    );
    let (ring, live) = (palette.window, palette.live);

    div()
        .flex_none()
        .relative()
        .child(badge(&entry.folder(), &entry.harness).with_spring(
            SharedString::from(format!("dim/{key}")),
            motion::spring(running),
            |badge, phase| badge.opacity(0.35 + 0.65 * phase.0.clamp(0., 1.)),
        ))
        .when(!dots.is_empty(), |cell| {
            cell.child(
                div()
                    .absolute()
                    .bottom_neg_0p5()
                    .right_neg_0p5()
                    .child(motion::slot(dots, move |_| {
                        div()
                            .size_2()
                            .rounded_full()
                            .border_1()
                            .border_color(ring)
                            .bg(live)
                            .into_any_element()
                    })),
            )
        })
}
