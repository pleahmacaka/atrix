use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Subscription, Window};

use super::Knowledge;
use super::store::{self, Doc};
use crate::menu;
use atrix_client::replica::{NOTES, now, top};
use atrix_client::vaults::{self, META};

const DISARM: Duration = Duration::from_secs(4);

#[derive(Clone, PartialEq, Hash)]
pub(super) enum Target {
    Vault,
    RenameVault(String),
    Folder(String),
    RenameFolder(String),
    RenameDoc(String),
}

pub(super) struct Naming {
    pub target: Target,
    pub input: Entity<InputState>,
    _subscription: Subscription,
}

impl Knowledge {
    pub(super) fn start_naming(
        &mut self,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit(cx);
        self.flush(cx);
        let value = match &target {
            Target::Vault | Target::Folder(_) => String::new(),
            Target::RenameVault(name) => name.clone(),
            Target::RenameFolder(path) => path.rsplit('/').next().unwrap_or(path).to_owned(),
            Target::RenameDoc(key) => (self.vault.docs.iter())
                .find(|doc| &doc.key == key)
                .map(|doc| doc.title.clone())
                .unwrap_or_default(),
        };
        if let Target::Folder(parent) = &target {
            self.collapsed.remove(parent);
        }
        let placeholder = match target {
            Target::RenameDoc(_) => "Untitled",
            Target::Vault | Target::RenameVault(_) => "Vault",
            _ => "Folder",
        };
        let input = cx.new(|cx| {
            let mut input = menu::field(placeholder, window, cx);
            input.set_value(value, window, cx);
            input
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if let InputEvent::PressEnter { .. } | InputEvent::Blur = event {
                this.finish_naming(window, cx);
            }
        });
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.naming = Some(Naming {
            target,
            input,
            _subscription: subscription,
        });
        self.failure = None;
        cx.notify();
    }

    pub(super) fn cancel_naming(&mut self, cx: &mut Context<Self>) {
        self.naming = None;
        cx.notify();
    }

    fn finish_naming(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(naming) = self.naming.take() else {
            return;
        };
        let name = naming.input.read(cx).value().trim().to_owned();
        cx.notify();
        let Some(root) = self.root.clone() else {
            return;
        };
        if name.is_empty() {
            return;
        }
        let folder = match &naming.target {
            Target::RenameVault(path) | Target::RenameFolder(path) | Target::Folder(path) => {
                Some(path.clone())
            }
            _ => None,
        };
        if let Some(folder) = folder.filter(|folder| self.lent(&format!("{folder}/"))) {
            let vault = top(&format!("{folder}/")).to_owned();
            self.report(
                Err(anyhow::anyhow!(
                    "{vault} is kept on another device. Change its folders on that device."
                )),
                cx,
            );
            return;
        }

        let done = match naming.target {
            Target::Vault => vaults::create(&root, &name).map(|()| self.reload(cx)),
            Target::RenameVault(from) => store::rename_folder(&root, &from, &name, &self.actor())
                .and_then(|_| vaults::rename(&root, &from, &name))
                .map(|()| self.reload(cx)),
            Target::Folder(parent) => store::create_folder(&root, &parent, &name).map(|path| {
                self.serial += 1;
                self.vault.folders.push(path);
                self.vault.folders.sort();
            }),
            Target::RenameFolder(path) => {
                store::rename_folder(&root, &path, &name, &self.actor()).map(|_| self.reload(cx))
            }
            Target::RenameDoc(key) => {
                if self.open.as_ref() == Some(&key) && !self.lent(&key) {
                    self.flush(cx);
                }
                match self.vault.docs.iter().find(|doc| doc.key == key).cloned() {
                    Some(doc) if doc.title == name => Ok(()),
                    Some(doc) if self.lent(&key) => {
                        self.rename_lent(doc, &name, cx);
                        return;
                    }
                    Some(doc) => {
                        store::rename_doc(&root, &doc, &name, &self.actor()).map(|renamed| {
                            if self.open.as_ref() == Some(&key) && self.conflict.is_none() {
                                self.page = None;
                            }
                            self.rekey(&key, renamed, cx);
                            self.reload(cx);
                        })
                    }
                    None => Ok(()),
                }
            }
        };
        self.report(done, cx);
    }

    fn report(&mut self, done: anyhow::Result<()>, cx: &mut Context<Self>) {
        self.failure = done.err().map(|error| format!("{error:#}").into());
        cx.notify();
    }

    pub(super) fn rekey(&mut self, old: &str, doc: Doc, cx: &mut Context<Self>) {
        let key = doc.key.clone();
        self.vault.docs.retain(|known| known.key != old);
        if self.open.as_deref() == Some(old) {
            self.open = Some(key.clone());
            if let Some(page) = self.page.as_mut() {
                page.key = key;
            }
        }
        self.replace(doc, cx);
    }

    pub(super) fn forget(&mut self, keys: &[String], cx: &mut Context<Self>) {
        self.serial += 1;
        if self.open.as_ref().is_some_and(|open| keys.contains(open)) {
            self.keep_still(cx);
            self.open = None;
            self.page = None;
            self.history = None;
            self.conflict = None;
        }
        self.vault.docs.retain(|doc| !keys.contains(&doc.key));
        self.graph.sync(&self.vault.docs);
        self.refresh_trash(cx);
    }

    pub(super) fn delete_doc(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if self.open.as_deref() == Some(key) && !self.lent(key) {
            self.commit(cx);
            self.flush(cx);
        }
        let Some(doc) = self.vault.docs.iter().find(|doc| doc.key == key).cloned() else {
            return;
        };
        if self.lent(key) {
            self.discard_lent(&doc, cx);
            return;
        }

        let done =
            store::trash(&root, &doc).map(|()| self.forget(std::slice::from_ref(&doc.key), cx));
        self.report(done, cx);
    }

    pub(super) fn delete_folder(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        self.commit(cx);
        self.flush(cx);

        let done = store::delete_folder(&root, path, &self.vault.docs);
        self.report(done, cx);
        self.reload(cx);
    }

    pub(super) fn move_to(&mut self, key: &str, folder: &str, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if self.open.as_deref() == Some(key) && !self.lent(key) {
            self.flush(cx);
        }
        let Some(doc) = self.vault.docs.iter().find(|doc| doc.key == key).cloned() else {
            return;
        };

        if self.lent(key) {
            self.collapsed.remove(folder);
            self.move_lent(doc, folder, cx);
            return;
        }
        let done = store::move_doc(&root, &doc, folder, &self.actor()).map(|moved| {
            self.collapsed.remove(folder);
            self.rekey(key, moved, cx);
            self.reload(cx);
        });
        self.report(done, cx);
    }

    pub(super) fn refresh_trash(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let loading = cx
            .background_executor()
            .spawn(async move { store::trashed(&root) });
        cx.spawn(async move |this, cx| {
            let trash = loading.await;
            let _ = this.update(cx, |this, cx| {
                this.trash = trash;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn restore_trashed(&mut self, slot: &str, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let Some(item) = self.trash.iter().find(|item| item.slot == slot).cloned() else {
            return;
        };

        let done = store::restore(&root, &item, &self.actor()).map(|doc| {
            let key = doc.key.clone();
            let mut path = String::new();
            for part in doc.folder().split('/').filter(|part| !part.is_empty()) {
                if !path.is_empty() {
                    path.push('/');
                }
                path.push_str(part);
                if !self.vault.folders.contains(&path) {
                    self.vault.folders.push(path.clone());
                }
            }
            self.vault.folders.sort();
            self.trash.retain(|known| known.slot != item.slot);
            self.replace(doc, cx);
            self.select(key, cx);
        });
        self.report(done, cx);
    }

    pub(super) fn arm(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if self.armed.as_ref().is_some_and(|(armed, _)| armed == key) {
            self.armed = None;
            return true;
        }
        let disarm = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DISARM).await;
            let _ = this.update(cx, |this, cx| {
                this.armed = None;
                cx.notify();
            });
        });
        self.armed = Some((key.to_owned(), disarm));
        cx.notify();

        false
    }

    pub(super) fn archive_vault(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let archived = self
            .vault
            .vaults
            .iter()
            .any(|vault| vault.name == name && vault.archived);
        self.commit(cx);
        self.flush(cx);
        let done = vaults::set(&root, name, Some(!archived), None);
        self.report(done, cx);
        self.reload(cx);
    }

    pub(super) fn shift_vault(&mut self, name: &str, up: bool, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let mut order: Vec<String> = (self.vault.vaults.iter())
            .filter(|vault| vault.name != META)
            .map(|vault| vault.name.clone())
            .collect();
        let Some(at) = order.iter().position(|known| known == name) else {
            return;
        };
        let Some(other) = (if up { at.checked_sub(1) } else { Some(at + 1) })
            .filter(|other| *other < order.len())
        else {
            return;
        };
        order.swap(at, other);
        let done = (order.iter().zip(1_i64..))
            .try_for_each(|(name, place)| vaults::set(&root, name, None, Some(place)));
        self.report(done, cx);
        self.reload(cx);
    }

    pub(super) fn delete_vault(&mut self, name: &str, cx: &mut Context<Self>) {
        if !self.arm(&format!("vault/{name}"), cx) {
            return;
        }
        let Some(root) = self.root.clone() else {
            return;
        };
        let Some(vault) = self
            .vault
            .vaults
            .iter()
            .find(|vault| vault.name == name)
            .cloned()
        else {
            return;
        };
        self.commit(cx);
        self.flush(cx);
        let done = store::delete_folder(&root, name, &self.vault.docs)
            .and_then(|()| NOTES.trash(&root, &vault.key, now()));
        self.report(done, cx);
        self.reload(cx);
    }

    pub(super) fn purge_trashed(&mut self, slot: &str, cx: &mut Context<Self>) {
        if !self.arm(slot, cx) {
            return;
        }
        let Some(root) = self.root.clone() else {
            return;
        };
        let Some(item) = self.trash.iter().find(|item| item.slot == slot).cloned() else {
            return;
        };

        let done = store::purge(&root, &item).map(|()| {
            self.trash.retain(|known| known.slot != item.slot);
        });
        self.report(done, cx);
    }
}
