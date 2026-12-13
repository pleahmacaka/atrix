use std::rc::Rc;

use atrix_client::SessionEntry;
use gpui_kit::assets::IconName;
use gpui_kit::component::command::{Command, CommandGroup, CommandItem};
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::{StyledExt, WindowExt, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, Window, div, px};

use super::devices::Listing;
use super::sessions::{key_text, live_icon};
use super::{Page, Section, Workspace};
use crate::style::Palette;

const QUICK_ACTIONS: [(IconName, &str); 4] = [
    (IconName::SquarePen, "New session"),
    (IconName::Search, "Search sessions"),
    (IconName::Settings, "Open settings"),
    (IconName::PanelLeft, "Toggle sidebar"),
];

impl Workspace {
    pub(super) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut groups = vec![
            CommandGroup::new().label("Actions").items(
                QUICK_ACTIONS
                    .iter()
                    .map(|(icon, label)| CommandItem::new().icon(*icon).label(*label)),
            ),
        ];
        let mut hits: Vec<Vec<(usize, SessionEntry)>> = Vec::new();

        for (index, device) in self.devices.iter().enumerate() {
            let Listing::Ready(sessions) = &device.listing else {
                continue;
            };
            if sessions.is_empty() || !self.visible(index) {
                continue;
            }

            let id = device.remote.id.to_string();
            let items = sessions.iter().map(|entry| {
                let folder = entry.folder();
                let label = entry.label();
                let text = key_text(&(id.clone(), entry.harness.clone(), entry.id.clone()));
                let unread = self.seen.unread(&text, entry.updated_at.as_deref());
                let bright = unread || entry.open || entry.live;
                let entry = entry.clone();
                CommandItem::new()
                    .label(label.clone())
                    .keywords([folder.clone(), device.remote.name.clone()])
                    .child(move |window, cx| {
                        let palette = Palette::of(cx);
                        h_flex()
                            .w_full()
                            .gap_3()
                            .when(!bright, |row| row.text_color(palette.muted))
                            .child(live_icon(&text, &entry, &palette, window, cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .when(unread, |title| title.font_semibold())
                                    .child(SharedString::from(label.clone())),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_sm()
                                    .text_color(palette.muted)
                                    .child(SharedString::from(folder.clone())),
                            )
                            .when(unread, |row| {
                                row.child(
                                    div().flex_none().size_2().rounded_full().bg(palette.unread),
                                )
                            })
                    })
            });
            groups.push(
                CommandGroup::new()
                    .label(device.remote.name.clone())
                    .items(items),
            );
            hits.push(
                sessions
                    .iter()
                    .map(|entry| (index, entry.clone()))
                    .collect(),
            );
        }

        let state = self.search.clone();
        state.update(cx, |state, cx| state.set_query("", window, cx));
        let view = cx.entity().downgrade();
        let hits = Rc::new(hits);

        window.open_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let hits = hits.clone();
            let mut command = Command::new(&state)
                .placeholder("Type an action or a session")
                .bordered(false)
                .max_h(px(420.))
                .on_confirm(move |path, window, cx| {
                    if path.section == 0 {
                        window.close_dialog(cx);
                        let row = path.row;
                        let _ = view.update(cx, |this, cx| this.run_quick(row, window, cx));
                        return;
                    }
                    let Some((device, entry)) = hits
                        .get(path.section - 1)
                        .and_then(|group| group.get(path.row))
                        .cloned()
                    else {
                        return;
                    };
                    window.close_dialog(cx);
                    let _ = view.update(cx, |this, cx| this.select(device, entry, window, cx));
                })
                .on_cancel(|window, cx| window.close_dialog(cx));
            for group in &groups {
                command = command.group(group.clone());
            }

            dialog
                .w(px(560.))
                .p_0()
                .entrance(DialogEntrance::FadeSlide)
                .bg(Palette::new(None).panel)
                .close_button(false)
                .child(command)
        });

        let state = self.search.clone();
        window.defer(cx, move |window, cx| {
            state.update(cx, |state, cx| state.focus(window, cx));
        });
    }

    fn run_quick(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        match row {
            0 => self.new_session(window, cx),
            1 => self.open_finder(window, cx),
            2 => {
                self.section_open = false;
                self.show(Page::Settings(Section::General), cx);
            }
            _ => {
                self.sidebar = !self.sidebar;
                cx.notify();
            }
        }
    }
}
