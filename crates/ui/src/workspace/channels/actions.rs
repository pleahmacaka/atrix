use atrix_client::bot::EVERYTHING;
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, WeakEntity, Window};

use super::Workspace;
use crate::agents;
use crate::style::Palette;

pub(super) struct ChannelMenu {
    pub(super) id: String,
    pub(super) harness: String,
    pub(super) harnesses: Vec<String>,
    pub(super) move_here: Option<String>,
}

impl ChannelMenu {
    pub(super) fn build(
        &self,
        popup: PopupMenu,
        view: &WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let everything = self.id == EVERYTHING;
        let mut popup = popup;

        if !everything {
            popup = popup.item(self.rename(view));
        }
        if !self.harnesses.is_empty() {
            let (view, id) = (view.clone(), self.id.clone());
            let (current, harnesses) = (self.harness.clone(), self.harnesses.clone());
            popup = popup.submenu_with_icon(
                Some(Icon::new(IconName::Bot)),
                "Harness",
                window,
                cx,
                move |menu, _, _| {
                    harnesses.iter().fold(menu, |menu, harness| {
                        menu.item(pick(&view, &id, harness, *harness == current))
                    })
                },
            );
        }
        if let Some(home) = self.move_here.clone() {
            let (view, id) = (view.clone(), self.id.clone());
            popup = popup.item(
                PopupMenuItem::new("Move to this device")
                    .icon(IconName::Monitor)
                    .on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.change_channel(&id, None, Some(&home), window, cx);
                        });
                    }),
            );
        }
        if !everything {
            popup = popup.separator().item(self.delete(view));
        }

        popup
    }

    fn rename(&self, view: &WeakEntity<Workspace>) -> PopupMenuItem {
        let (view, id) = (view.clone(), self.id.clone());

        PopupMenuItem::new("Rename")
            .icon(IconName::Pencil)
            .on_click(move |_, window, cx| {
                let id = id.clone();
                let _ = view.update(cx, |this, cx| {
                    this.start_naming(Some(id), window, cx);
                });
            })
    }

    fn delete(&self, view: &WeakEntity<Workspace>) -> PopupMenuItem {
        let (view, id) = (view.clone(), self.id.clone());

        PopupMenuItem::element(|_, _| {
            let danger = Palette::new(None).danger;
            h_flex()
                .gap_2()
                .text_color(danger)
                .child(Icon::new(IconName::Trash).size_4().text_color(danger))
                .child("Delete")
        })
        .on_click(move |_, window, cx| {
            let _ = view.update(cx, |this, cx| {
                this.delete_channel(&id, window, cx);
            });
        })
    }
}

fn pick(view: &WeakEntity<Workspace>, id: &str, harness: &str, current: bool) -> PopupMenuItem {
    let (view, id, picked) = (view.clone(), id.to_owned(), harness.to_owned());

    PopupMenuItem::new(agents::name(harness))
        .checked(current)
        .on_click(move |_, window, cx| {
            let _ = view.update(cx, |this, cx| {
                this.change_channel(&id, Some(&picked), None, window, cx);
            });
        })
}
