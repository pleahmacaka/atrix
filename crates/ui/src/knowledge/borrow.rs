use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use atrix_client::Remote;
use atrix_client::replica::{Lent, NOTES, Saved, hash, remote_folders, set_remote_folders, top};
use gpui_kit::{Context, Window};

use super::Knowledge;
use super::store::{self, Doc, Edit};
use super::sync::Theirs;

const SENDING: &str = "The note is still being saved. Try again in a moment.";

const UNREADABLE: &str = "The saved note cannot be read. Reload it and try again.";

pub(super) type Holders = BTreeMap<String, Option<Remote>>;

pub(super) type Texts = Arc<BTreeMap<String, String>>;

fn online(holders: &Holders) -> Vec<(&String, bool)> {
    (holders.iter())
        .map(|(name, holder)| (name, holder.is_some()))
        .collect()
}

pub(super) async fn borrow(remote: Remote, names: Vec<String>, known: Texts) -> Lent {
    let peers = remote.peers().await;

    NOTES.borrow(&peers, names, &known).await
}

pub(super) fn unkept(name: &str) -> String {
    format!("No other device keeps {name}. Keep it on a second device first, then try again.")
}

pub(super) async fn release(
    root: PathBuf,
    host: Remote,
    name: String,
    holder: Option<Remote>,
) -> anyhow::Result<bool> {
    let found = match holder {
        Some(holder) => Some(holder),
        None => {
            let peers = host.peers().await;
            NOTES.holder(&peers, &name).await
        }
    };
    let Some(holder) = found else {
        return Ok(false);
    };
    NOTES.release(&root, &holder, &name).await?;
    let mut folders = remote_folders(&root);
    if !folders.contains(&name) {
        folders.push(name);
    }
    set_remote_folders(&root, &folders)?;

    Ok(true)
}

pub(super) fn keep(root: &Path, name: &str) -> anyhow::Result<()> {
    let mut folders = remote_folders(root);
    folders.retain(|known| known != name);

    set_remote_folders(root, &folders)
}

pub(super) fn offline(name: &str) -> String {
    format!("No device that keeps {name} is online. Turn on a device that keeps it and try again.")
}

impl Knowledge {
    pub(super) fn lent(&self, key: &str) -> bool {
        self.vault.remote.iter().any(|name| name == top(key))
    }

    pub(super) fn adopt_lent(&mut self, lent: Lent, serial: u64, cx: &mut Context<Self>) {
        if online(&self.holders) != online(&lent.holders) {
            cx.notify();
        }
        self.holders = lent.holders;
        let mut texts = lent.texts;
        for (key, text) in self.lent.iter() {
            if self.holders.get(top(key)).is_some_and(Option::is_none) {
                texts.insert(key.clone(), text.clone());
            }
        }
        if serial == self.serial && self.sending.is_empty() && *self.lent != texts {
            self.lent = Arc::new(texts);
            self.pulse = 0;
        }
        self.retry_lent(cx);
    }

    fn retry_lent(&mut self, cx: &mut Context<Self>) {
        let open = self.current().map(|doc| doc.id.clone());
        let waiting: Vec<_> = (self.unsent.iter())
            .filter(|(id, _)| !self.sending.contains(*id))
            .filter(|(_, (base, _))| {
                self.holders
                    .get(top(&base.key))
                    .is_some_and(Option::is_some)
            })
            .filter(|(id, (base, _))| self.doc(id).is_none_or(|doc| doc.raw() == base.raw()))
            .map(|(id, (base, edit))| (id.clone(), base.clone(), edit.clone()))
            .collect();

        for (id, base, edit) in waiting {
            if open.as_ref() == Some(&id) && self.page.is_some() {
                self.flush(cx);
            } else {
                self.send_lent(base, edit, None, cx);
            }
        }
    }

    pub(super) fn relend(&mut self, old: &str, doc: &Doc) {
        if self.lent(&doc.key) {
            let texts = Arc::make_mut(&mut self.lent);
            texts.remove(old);
            texts.insert(doc.key.clone(), doc.raw().to_owned());
        }
    }

    pub(super) fn lend_into(&self, vault: &mut store::Vault) {
        let texts: Vec<_> = (self.lent.iter())
            .filter(|(key, _)| vault.remote.iter().any(|name| name == top(key)))
            .collect();
        for (key, _) in &texts {
            let mut folder = key.as_str();
            while let Some((parent, _)) = folder.rsplit_once('/') {
                if !vault.folders.iter().any(|known| known == parent) {
                    vault.folders.push(parent.to_owned());
                }
                folder = parent;
            }
        }
        vault.folders.sort();
        vault.docs.extend(
            (texts.into_iter()).filter_map(|(key, text)| store::borrowed(key, text.clone())),
        );
    }

    fn latest(&mut self, doc: &Doc, cx: &mut Context<Self>) -> Edit {
        if let Some(page) = self.page.as_mut().filter(|page| page.key == doc.key) {
            return page.collect(doc, cx);
        }

        (self.unsent.get(&doc.id))
            .filter(|(base, _)| base.raw() == doc.raw())
            .map_or_else(|| doc.edit(), |(_, edit)| edit.clone())
    }

    pub(super) fn rename_lent(&mut self, doc: Doc, title: &str, cx: &mut Context<Self>) {
        let key = store::named(doc.folder(), title);
        let edit = Edit {
            title: title.trim().to_owned(),
            ..self.latest(&doc, cx)
        };
        self.send_lent(doc, edit, Some(key), cx);
    }

    pub(super) fn move_lent(&mut self, doc: Doc, folder: &str, cx: &mut Context<Self>) {
        if top(&format!("{folder}/")) != top(&doc.key) {
            self.failure = Some(
                "Borrowed notes move only inside their vault. Choose a folder in the same vault."
                    .into(),
            );
            cx.notify();
            return;
        }
        let file = doc.key.rsplit('/').next().unwrap_or(&doc.key);
        let key = format!("{folder}/{file}");
        let edit = self.latest(&doc, cx);
        self.send_lent(doc, edit, Some(key), cx);
    }

    fn unsaved(&mut self, doc: &Doc, message: String, cx: &mut Context<Self>) {
        if self.current().is_some_and(|open| open.id == doc.id) {
            self.note = Some(message.into());
        } else {
            self.failure = Some(format!("{} is not saved. {message}", doc.title).into());
        }
        cx.notify();
    }

    pub(super) fn send_lent(
        &mut self,
        doc: Doc,
        edit: Edit,
        target: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let moving = target.is_some();
        if self.sending.contains(&doc.id) {
            if moving {
                self.failure = Some(SENDING.into());
                cx.notify();
            } else {
                self.unsent.insert(doc.id.clone(), (doc, edit));
            }
            return;
        }
        let known = if moving {
            self.latest(&doc, cx)
        } else {
            edit.clone()
        };
        let text = match store::compose(&doc, edit, &self.actor()) {
            Ok(Some(text)) => text,
            Ok(None) if !moving => {
                self.unsent.remove(&doc.id);
                return;
            }
            Ok(None) => doc.raw().to_owned(),
            Err(error) => {
                self.unsaved(&doc, format!("{error:#}"), cx);
                return;
            }
        };
        if known != doc.edit() {
            (self.unsent).insert(doc.id.clone(), (doc.clone(), known.clone()));
        }
        let name = top(&doc.key).to_owned();
        let Some(holder) = self.holders.get(&name).cloned().flatten() else {
            self.unsaved(&doc, offline(&name), cx);
            return;
        };
        self.sending.insert(doc.id.clone());
        let base = hash(doc.raw());
        let key = target.unwrap_or_else(|| doc.key.clone());
        let from = (key != doc.key).then(|| doc.key.clone());
        let runtime = cx.global::<crate::Runtime>().0.clone();
        let sent = text.clone();
        let sending = runtime.spawn(async move {
            NOTES
                .send(&holder, &key, &sent, &base, from.as_deref())
                .await
        });

        cx.spawn(async move |this, cx| {
            let saved = sending.await;
            let _ = this.update(cx, |this, cx| {
                this.sending.remove(&doc.id);
                match saved {
                    Ok(Ok(Saved::Done(key))) => match store::borrowed(&key, text) {
                        Some(saved) => this.landed(&doc, saved, &known, moving, cx),
                        None => this.unsaved(&doc, UNREADABLE.into(), cx),
                    },
                    Ok(Ok(Saved::Conflict(theirs))) => this.disputed(&doc, theirs, moving, cx),
                    Ok(Err(error)) => this.unsaved(&doc, format!("{error:#}"), cx),
                    Err(_) => this.unsaved(&doc, offline(&name), cx),
                }
            });
        })
        .detach();
    }

    fn landed(
        &mut self,
        doc: &Doc,
        saved: Doc,
        known: &Edit,
        moving: bool,
        cx: &mut Context<Self>,
    ) {
        let mut late = self.unsent.remove(&doc.id).map(|(_, late)| late);
        let open = self.open.as_deref() == Some(doc.key.as_str());
        if open {
            self.note = None;
            if moving && let Some(mut page) = self.page.take() {
                late = Some(page.collect(doc, cx));
            } else {
                self.mark_saved(cx);
            }
        }
        self.relend(&doc.key, &saved);
        self.rekey(&doc.key, saved.clone(), cx);

        if let Some(late) = late.filter(|late| late != known) {
            let late = late.onto(known, &saved);
            self.send_lent(saved, late, None, cx);
        }
    }

    fn disputed(&mut self, doc: &Doc, theirs: String, moving: bool, cx: &mut Context<Self>) {
        self.asked = None;
        let theirs = store::borrowed(&doc.key, theirs);
        match theirs {
            Some(theirs) if self.open.as_deref() == Some(doc.key.as_str()) && !moving => {
                self.conflict = Some(Theirs::Changed(Box::new(theirs)));
            }
            _ => {
                let next = if moving {
                    "Try again in a moment."
                } else {
                    "Open it and choose a version."
                };
                self.failure =
                    Some(format!("{} changed on another device. {next}", doc.title).into());
            }
        }
        cx.notify();
    }

    pub(super) fn discard_lent(&mut self, doc: &Doc, cx: &mut Context<Self>) {
        if self.sending.contains(&doc.id) {
            self.failure = Some(SENDING.into());
            cx.notify();
            return;
        }
        let name = top(&doc.key).to_owned();
        let Some(holder) = self.holders.get(&name).cloned().flatten() else {
            self.failure = Some(offline(&name).into());
            cx.notify();
            return;
        };
        let (key, id) = (doc.key.clone(), doc.id.clone());
        let runtime = cx.global::<crate::Runtime>().0.clone();
        runtime.spawn(async move {
            if let Err(error) = NOTES.discard(&holder, &key, &id).await {
                log::debug!("cannot delete {key}: {error:#}");
            }
        });
        Arc::make_mut(&mut self.lent).remove(&doc.key);
        self.unsent.remove(&doc.id);
        self.forget(std::slice::from_ref(&doc.key), cx);
    }

    pub(super) fn set_storage(&mut self, name: &str, remote: bool, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if remote {
            if !self.arm(&format!("storage/{name}"), cx) {
                return;
            }
            let holder = self.holders.get(name).cloned().flatten();
            let Some(host) = self.remote.clone() else {
                return;
            };
            let label = name.to_owned();
            let name = name.to_owned();
            let runtime = cx.global::<crate::Runtime>().0.clone();
            let checking = runtime.spawn(release(root, host, name, holder));
            cx.spawn(async move |this, cx| {
                let done = checking.await;
                let _ = this.update(cx, |this, cx| {
                    match done {
                        Ok(Ok(true)) => this.failure = None,
                        Ok(Ok(false)) => this.failure = Some(unkept(&label).into()),
                        Ok(Err(error)) => this.failure = Some(format!("{error:#}").into()),
                        Err(_) => this.failure = Some(offline(&label).into()),
                    }
                    this.reload(cx);
                });
            })
            .detach();
            return;
        }

        let done = keep(&root, name);
        Arc::make_mut(&mut self.lent).retain(|key, _| top(key) != name);
        self.holders.remove(name);
        self.failure = done.err().map(|error| format!("{error:#}").into());
        self.reload(cx);
    }
}

impl Knowledge {
    pub(super) fn create_lent(
        &mut self,
        folder: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = top(&format!("{folder}/")).to_owned();
        let Some(holder) = self.holders.get(&name).cloned().flatten() else {
            self.failure = Some(offline(&name).into());
            cx.notify();
            return;
        };
        let draft = match store::draft(&folder, "Untitled", &self.actor()) {
            Ok(draft) => draft,
            Err(error) => {
                self.failure = Some(format!("{error:#}").into());
                cx.notify();
                return;
            }
        };
        let text = draft.raw().to_owned();
        let (key, sent) = (draft.key.clone(), text.clone());
        let runtime = cx.global::<crate::Runtime>().0.clone();
        let placing = runtime.spawn(async move { NOTES.place(&holder, &key, &sent).await });

        cx.spawn_in(window, async move |this, cx| {
            let placed = placing.await;
            let _ = this.update_in(cx, |this, window, cx| match placed {
                Ok(Ok(key)) => {
                    if let Some(doc) = store::borrowed(&key, text) {
                        this.relend(&key, &doc);
                        this.created(doc, window, cx);
                    }
                }
                Ok(Err(error)) => {
                    this.failure = Some(format!("{error:#}").into());
                    cx.notify();
                }
                Err(_) => {
                    this.failure = Some(offline(&name).into());
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
