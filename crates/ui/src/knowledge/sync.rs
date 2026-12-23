use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Window, div};

use atrix_client::replica::NOTES;

use super::Knowledge;
use super::store::{self, Conflict, Disk, Doc, Edit};
use crate::motion;
use crate::style::Palette;
use crate::workspace::MOBILE;

const POLL: Duration = Duration::from_secs(2);

const HIDDEN: Duration = Duration::from_secs(30);

const ASK: Duration = Duration::from_secs(10);

pub(super) enum Theirs {
    Changed(Box<Doc>),
    Deleted,
}

impl Knowledge {
    pub(super) fn watch(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut synced: Option<Instant> = None;
            loop {
                cx.background_executor().timer(POLL).await;
                let idle = !MOBILE || synced.is_some_and(|at| at.elapsed() < HIDDEN);
                let Ok(target) = this.update(cx, |this, cx| {
                    if this.hidden && this.unsent.is_empty() && idle {
                        return None;
                    }
                    let root = this.root.clone()?;
                    let host = this.remote.clone();
                    let runtime = cx.global::<crate::Runtime>().0.clone();
                    let due = this.asked.is_none_or(|at| at.elapsed() >= ASK);
                    let lent = (due && !this.vault.remote.is_empty() && !MOBILE).then(|| {
                        this.asked = Some(Instant::now());
                        (this.vault.remote.clone(), this.lent.clone())
                    });

                    Some((root, this.serial, host, runtime, lent))
                }) else {
                    break;
                };
                let Some((root, serial, host, runtime, lent)) = target else {
                    continue;
                };
                if let Some(remote) = host.clone().filter(|_| MOBILE) {
                    synced = Some(Instant::now());
                    let dir = root.clone();
                    let synced = runtime
                        .spawn(async move { NOTES.sync(&dir, &remote).await })
                        .await;
                    if let Ok(Err(error)) = synced {
                        log::debug!("cannot sync notes: {error:#}");
                    }
                }
                if let (Some(host), Some((names, known))) = (host, lent) {
                    let borrowed = runtime
                        .spawn(super::borrow::borrow(host, names, known))
                        .await;
                    if let Ok(borrowed) = borrowed
                        && this
                            .update(cx, |this, cx| this.adopt_lent(borrowed, serial, cx))
                            .is_err()
                    {
                        break;
                    }
                }
                let Ok(pulse) = this.update(cx, |this, _| this.pulse) else {
                    break;
                };
                let disk = cx
                    .background_executor()
                    .spawn(async move { store::changed(&root, pulse) })
                    .await;
                let Some(disk) = disk else {
                    continue;
                };
                if this
                    .update(cx, |this, cx| this.absorb(serial, disk, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn absorb(&mut self, serial: u64, disk: Disk, cx: &mut Context<Self>) {
        if self.loaded && serial == self.serial {
            self.merge(disk, cx);
        }
    }

    pub(super) fn merge(&mut self, disk: Disk, cx: &mut Context<Self>) {
        let Disk {
            pulse,
            mut vault,
            trash,
        } = disk;
        self.pulse = pulse;
        self.lend_into(&mut vault);
        if self.trash != trash {
            self.trash = trash;
            cx.notify();
        }
        let same = self.vault.folders == vault.folders
            && self.vault.vaults == vault.vaults
            && self.vault.remote == vault.remote
            && self.vault.docs.len() == vault.docs.len()
            && (self.vault.docs.iter().zip(&vault.docs))
                .all(|(a, b)| a.key == b.key && a.raw() == b.raw());
        if same {
            return;
        }

        if let Some(doc) = self.current().cloned() {
            let dirty = self.conflict.is_some() || self.dirty(&doc, cx);
            let found = (vault.docs.iter())
                .position(|known| known.id == doc.id && known.key == doc.key)
                .or_else(|| vault.docs.iter().position(|known| known.id == doc.id));
            match found {
                Some(at) if vault.docs[at].raw() == doc.raw() => {
                    self.follow_key(&vault.docs[at].key);
                }
                Some(at) if dirty => {
                    let theirs = std::mem::replace(&mut vault.docs[at], doc);
                    self.conflict = Some(Theirs::Changed(Box::new(theirs)));
                }
                Some(at) => {
                    let key = vault.docs[at].key.clone();
                    self.follow_key(&key);
                    self.page = None;
                    self.history = None;
                }
                None if dirty => {
                    vault.docs.push(doc);
                    self.conflict = Some(Theirs::Deleted);
                }
                None => self.keep_still(cx),
            }
        }

        self.vault = vault;
        self.serial += 1;
        self.graph.sync(&self.vault.docs);
        cx.notify();
    }

    fn follow_key(&mut self, key: &str) {
        if self.open.as_deref() != Some(key) {
            self.open = Some(key.to_owned());
            if let Some(page) = self.page.as_mut() {
                page.key = key.to_owned();
            }
        }
    }

    fn dirty(&mut self, doc: &Doc, cx: &mut Context<Self>) -> bool {
        self.page
            .as_mut()
            .filter(|page| page.key == doc.key)
            .is_some_and(|page| page.collect(doc, cx) != doc.edit())
    }

    pub(super) fn failed(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        match error.downcast::<Conflict>() {
            Ok(Conflict(theirs)) => self.conflict = Some(Theirs::Changed(theirs)),
            Err(error) => self.note = Some(format!("{error:#}").into()),
        }
        cx.notify();
    }

    fn keep_mine(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Some(doc)) = (self.root.clone(), self.current().cloned()) else {
            return;
        };
        let actor = self.actor();
        let Some(page) = self.page.as_mut() else {
            return;
        };
        let mine = page.collect(&doc, cx);
        let lent = self.lent(&doc.key);

        let done = match self.conflict.take() {
            None => return,
            Some(Theirs::Deleted) if lent => {
                let edit = Edit {
                    updated: store::now(),
                    ..mine
                };
                self.send_lent(doc, edit, None, cx);
                return;
            }
            Some(Theirs::Deleted) => store::revive(&root, &doc, mine, &actor),
            Some(Theirs::Changed(theirs)) => {
                let edit = Edit {
                    created: theirs.created.clone(),
                    updated: theirs.updated.clone(),
                    ..mine
                };
                if lent {
                    self.relend(&doc.key, &theirs);
                    self.rekey(&doc.key, (*theirs).clone(), cx);
                    self.send_lent(*theirs, edit, None, cx);
                    return;
                }
                store::replace(&root, &theirs, edit, &actor)
            }
        };
        match done {
            Ok(saved) => {
                self.note = None;
                self.rekey(&doc.key, saved, cx);
            }
            Err(error) => self.failed(error, cx),
        }
    }

    fn take_theirs(&mut self, cx: &mut Context<Self>) {
        let (Some(theirs), Some(doc)) = (self.conflict.take(), self.current().cloned()) else {
            return;
        };
        self.unsent.remove(&doc.id);
        self.note = None;
        match theirs {
            Theirs::Changed(theirs) => {
                self.page = None;
                self.history = None;
                self.relend(&doc.key, &theirs);
                self.rekey(&doc.key, *theirs, cx);
            }
            Theirs::Deleted => self.forget(std::slice::from_ref(&doc.key), cx),
        }
    }

    pub(super) fn render_conflict(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let deleted = (self.conflict.as_ref()).map(|theirs| matches!(theirs, Theirs::Deleted));
        let shown = motion::presence("kg-conflict", deleted, window, cx);

        motion::band(shown, |deleted| {
            let cause = if *deleted {
                "The note was deleted on disk while you edited it. Keep your version or delete it."
            } else {
                "The note changed on disk while you edited it. Keep your version or take the one on disk."
            };

            h_flex()
                .w_full()
                .flex_wrap()
                .gap_3()
                .px_3()
                .py_2()
                .rounded_lg()
                .bg(palette.raised)
                .text_sm()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size_4()
                        .text_color(palette.danger),
                )
                .child(div().flex_1().min_w_0().child(cause))
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("kg-keep-mine")
                                .ghost()
                                .small()
                                .label("Keep mine")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.keep_mine(cx))),
                        )
                        .child(
                            Button::new("kg-take-theirs")
                                .small()
                                .label(if *deleted { "Delete" } else { "Take theirs" })
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.take_theirs(cx))),
                        ),
                )
                .into_any_element()
        })
    }
}
