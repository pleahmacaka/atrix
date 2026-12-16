use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use atrix_client::Remote;
use atrix_client::replica::{Lent, NOTES, Saved, hash, remote_folders, set_remote_folders, top};
use gpui_kit::{Context, Window};

use super::Knowledge;
use super::store::{self, Doc, Edit};

pub(super) type Holders = BTreeMap<String, Option<Remote>>;

pub(super) async fn borrow(
    remote: Remote,
    names: Vec<String>,
    known: BTreeMap<String, String>,
) -> Lent {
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
            NOTES.holder(&peers, &name).await.map(|(holder, _)| holder)
        }
    };
    let Some(holder) = found else {
        return Ok(false);
    };
    NOTES.sync(&root, &holder).await?;
    NOTES.evict(&root, &name)?;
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

    pub(super) fn adopt_lent(&mut self, lent: Lent) {
        self.holders = lent.holders;
        self.lent = lent.texts;
    }

    pub(super) fn lent_docs(&self) -> Vec<Doc> {
        (self.lent.iter())
            .filter_map(|(key, text)| store::borrowed(key, text.clone()))
            .collect()
    }

    pub(super) fn lend_into(&self, vault: &mut store::Vault) {
        for key in self.lent.keys() {
            let mut folder = key.as_str();
            while let Some((parent, _)) = folder.rsplit_once('/') {
                if !vault.folders.iter().any(|known| known == parent) {
                    vault.folders.push(parent.to_owned());
                }
                folder = parent;
            }
        }
        vault.folders.sort();
        vault.docs.extend(self.lent_docs());
    }

    pub(super) fn save_lent(&mut self, doc: Doc, edit: Edit, cx: &mut Context<Self>) {
        self.send_lent(doc, edit, None, cx);
    }

    pub(super) fn rename_lent(&mut self, doc: Doc, title: &str, cx: &mut Context<Self>) {
        let key = store::named(doc.folder(), title);
        let edit = Edit {
            title: title.trim().to_owned(),
            ..doc.edit()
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
        let edit = doc.edit();
        self.send_lent(doc, edit, Some(key), cx);
    }

    fn send_lent(&mut self, doc: Doc, edit: Edit, target: Option<String>, cx: &mut Context<Self>) {
        let name = top(&doc.key).to_owned();
        let Some(holder) = self.holders.get(&name).cloned().flatten() else {
            self.note = Some(offline(&name).into());
            cx.notify();
            return;
        };
        let text = match store::compose(&doc, edit, &self.actor()) {
            Ok(Some(text)) => text,
            Ok(None) if target.is_none() => return,
            Ok(None) => doc.raw().to_owned(),
            Err(error) => {
                self.note = Some(format!("{error:#}").into());
                cx.notify();
                return;
            }
        };
        let base = hash(doc.raw());
        let old = doc.key.clone();
        let key = target.unwrap_or_else(|| old.clone());
        let from = (key != old).then(|| old.clone());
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
                match saved {
                    Ok(Ok(Saved::Done(key))) => {
                        this.lent.remove(&old);
                        this.lent.insert(key.clone(), text.clone());
                        if let Some(saved) = store::borrowed(&key, text) {
                            this.rekey(&old, saved, cx);
                        }
                    }
                    Ok(Ok(Saved::Conflict(theirs))) => {
                        this.conflict = store::borrowed(&doc.key, theirs);
                    }
                    Ok(Err(error)) => this.note = Some(format!("{error:#}").into()),
                    Err(_) => this.note = Some(offline(&name).into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn discard_lent(&mut self, doc: &Doc, cx: &mut Context<Self>) {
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
        self.lent.remove(&doc.key);
        self.serial += 1;
        self.vault.docs.retain(|known| known.key != doc.key);
        cx.notify();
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
        self.lent.retain(|key, _| top(key) != name);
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
                    this.lent.insert(key.clone(), text.clone());
                    if let Some(doc) = store::borrowed(&key, text) {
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
