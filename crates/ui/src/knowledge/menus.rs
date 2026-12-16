use atrix_client::replica::top;
use atrix_client::vaults::META;
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, WeakEntity, Window};

use super::Knowledge;
use super::tree::Target;
use crate::style::Palette;

impl Knowledge {
    pub(super) fn doc_menu(
        &self,
        key: String,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let view = cx.entity().downgrade();
        let here = key
            .rsplit_once('/')
            .map_or("", |(folder, _)| folder)
            .to_owned();
        let locked = self.archived(&key);
        let folders: Vec<String> = (self.vault.folders.iter())
            .filter(|folder| {
                top(&format!("{folder}/")) != META && !self.archived(&format!("{folder}/"))
            })
            .cloned()
            .collect();

        move |popup, window, cx| {
            if locked {
                return popup;
            }
            let (rename, delete) = (view.clone(), view.clone());
            let (renamed, deleted) = (key.clone(), key.clone());
            let moving = view.clone();
            let moved = key.clone();
            let folders = folders.clone();
            let here = here.clone();

            popup
                .item(
                    PopupMenuItem::new("Rename")
                        .icon(IconName::Pencil)
                        .on_click(move |_, window, cx| {
                            let target = Target::RenameDoc(renamed.clone());
                            let _ = rename.update(cx, |this, cx| {
                                this.start_naming(target, window, cx);
                            });
                        }),
                )
                .submenu_with_icon(
                    Some(Icon::new(IconName::FolderInput)),
                    "Move to",
                    window,
                    cx,
                    move |mut menu, _, _| {
                        for folder in &folders {
                            let (view, key, folder) =
                                (moving.clone(), moved.clone(), folder.clone());
                            menu = menu.item(
                                PopupMenuItem::new(folder.clone())
                                    .checked(folder == here)
                                    .on_click(move |_, _, cx| {
                                        let _ = view.update(cx, |this, cx| {
                                            this.move_to(&key, &folder, cx);
                                        });
                                    }),
                            );
                        }
                        menu
                    },
                )
                .separator()
                .item(danger("Delete").on_click(move |_, _, cx| {
                    let _ = delete.update(cx, |this, cx| this.delete_doc(&deleted, cx));
                }))
        }
    }
}

pub(super) fn area_menu(popup: PopupMenu, view: &WeakEntity<Knowledge>) -> PopupMenu {
    let view = view.clone();

    popup.item(
        PopupMenuItem::new("New vault")
            .icon(IconName::Vault)
            .on_click(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| this.start_naming(Target::Vault, window, cx));
            }),
    )
}

fn creation(popup: PopupMenu, view: &WeakEntity<Knowledge>, folder: String) -> PopupMenu {
    let (note, nested) = (view.clone(), view.clone());
    let parent = folder.clone();

    popup
        .item(
            PopupMenuItem::new("New note")
                .icon(IconName::FilePlus)
                .on_click(move |_, window, cx| {
                    let folder = folder.clone();
                    let _ = note.update(cx, |this, cx| this.create(Some(folder), window, cx));
                }),
        )
        .item(
            PopupMenuItem::new("New folder")
                .icon(IconName::FolderPlus)
                .on_click(move |_, window, cx| {
                    let target = Target::Folder(parent.clone());
                    let _ = nested.update(cx, |this, cx| this.start_naming(target, window, cx));
                }),
        )
}

pub(super) fn folder_menu(
    popup: PopupMenu,
    view: &WeakEntity<Knowledge>,
    path: &str,
    locked: bool,
) -> PopupMenu {
    if locked {
        return popup;
    }
    let (rename, delete) = (view.clone(), view.clone());
    let (renamed, deleted) = (path.to_owned(), path.to_owned());

    creation(popup, view, path.to_owned())
        .separator()
        .item(
            PopupMenuItem::new("Rename")
                .icon(IconName::Pencil)
                .on_click(move |_, window, cx| {
                    let target = Target::RenameFolder(renamed.clone());
                    let _ = rename.update(cx, |this, cx| this.start_naming(target, window, cx));
                }),
        )
        .separator()
        .item(danger("Delete").on_click(move |_, _, cx| {
            let _ = delete.update(cx, |this, cx| this.delete_folder(&deleted, cx));
        }))
}

pub(super) fn vault_menu(
    popup: PopupMenu,
    view: &WeakEntity<Knowledge>,
    name: &str,
    archived: bool,
    remote: bool,
) -> PopupMenu {
    let popup = if archived {
        popup
    } else {
        creation(popup, view, name.to_owned())
    };
    if name == META {
        return popup;
    }
    let act = |label: &'static str,
               icon: IconName,
               run: fn(&mut Knowledge, &str, &mut Window, &mut Context<Knowledge>)| {
        let (view, name) = (view.clone(), name.to_owned());
        PopupMenuItem::new(label)
            .icon(icon)
            .on_click(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| run(this, &name, window, cx));
            })
    };

    popup
        .separator()
        .item(act("Rename", IconName::Pencil, |this, name, window, cx| {
            this.start_naming(Target::RenameVault(name.to_owned()), window, cx);
        }))
        .item(if archived {
            act(
                "Unarchive",
                IconName::ArchiveRestore,
                |this, name, _, cx| this.archive_vault(name, cx),
            )
        } else {
            act("Archive", IconName::Archive, |this, name, _, cx| {
                this.archive_vault(name, cx)
            })
        })
        .separator()
        .item({
            let (view, name) = (view.clone(), name.to_owned());
            PopupMenuItem::new("Keep on this device")
                .checked(!remote)
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| this.set_storage(&name, false, cx));
                })
        })
        .item({
            let (view, name) = (view.clone(), name.to_owned());
            PopupMenuItem::new("On demand")
                .checked(remote)
                .on_click(move |_, _, cx| {
                    if !remote {
                        let _ = view.update(cx, |this, cx| this.set_storage(&name, true, cx));
                    }
                })
        })
        .separator()
        .item(act("Move up", IconName::ArrowUp, |this, name, _, cx| {
            this.shift_vault(name, true, cx)
        }))
        .item(act(
            "Move down",
            IconName::ArrowDown,
            |this, name, _, cx| this.shift_vault(name, false, cx),
        ))
        .separator()
        .item({
            let (view, name) = (view.clone(), name.to_owned());
            danger("Delete").on_click(move |_, _, cx| {
                let _ = view.update(cx, |this, cx| this.delete_vault(&name, cx));
            })
        })
}

pub(super) fn danger(label: &'static str) -> PopupMenuItem {
    PopupMenuItem::element(move |_, _| {
        let danger = Palette::new(None).danger;
        h_flex()
            .gap_2()
            .text_color(danger)
            .child(Icon::new(IconName::Trash).size_4().text_color(danger))
            .child(label)
    })
}
