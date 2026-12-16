use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Window, div};

use atrix_client::replica::NOTES;

use super::Knowledge;
use super::store::{self, Conflict, Doc, Edit, Trashed, Vault};
use crate::motion;
use crate::style::Palette;
use crate::workspace::MOBILE;

const POLL: Duration = Duration::from_secs(2);

impl Knowledge {
    pub(super) fn watch(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let Ok(target) = this.update(cx, |this, cx| {
                    let host = this.remote.clone();
                    let runtime = cx.global::<crate::Runtime>().0.clone();
                    let lent = (!this.vault.remote.is_empty() && !MOBILE)
                        .then(|| (this.vault.remote.clone(), this.lent.clone()));
                    this.root
                        .clone()
                        .map(|root| (root, this.serial, host, runtime, lent))
                }) else {
                    break;
                };
                let Some((root, serial, host, runtime, lent)) = target else {
                    continue;
                };
                if let Some(remote) = host.clone().filter(|_| MOBILE) {
                    let dir = root.clone();
                    let synced = runtime
                        .spawn(async move { NOTES.sync(&dir, &remote).await })
                        .await;
                    if let Ok(Err(error)) = synced {
                        log::debug!("cannot sync notes: {error:#}");
                    }
                }
                let disk = cx
                    .background_executor()
                    .spawn(async move { (store::load(&root), store::trashed(&root)) })
                    .await;
                if let (Some(host), Some((names, known))) = (host, lent) {
                    let borrowed = runtime
                        .spawn(super::borrow::borrow(host, names, known))
                        .await;
                    if let Ok(borrowed) = borrowed
                        && this
                            .update(cx, |this, _| this.adopt_lent(borrowed))
                            .is_err()
                    {
                        break;
                    }
                }
                let disk = match this.update(cx, |this, _| {
                    let (mut vault, trash) = disk;
                    this.lend_into(&mut vault);
                    (vault, trash)
                }) {
                    Ok(disk) => disk,
                    Err(_) => break,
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

    fn absorb(
        &mut self,
        serial: u64,
        (mut vault, trash): (Vault, Vec<Trashed>),
        cx: &mut Context<Self>,
    ) {
        if !self.loaded || serial != self.serial {
            return;
        }
        if self.trash != trash {
            self.trash = trash;
            cx.notify();
        }
        let same = self.vault.folders == vault.folders
            && self.vault.docs.len() == vault.docs.len()
            && (self.vault.docs.iter().zip(&vault.docs))
                .all(|(a, b)| a.key == b.key && a.version() == b.version());
        if same {
            return;
        }

        if let Some(doc) = self.current().cloned() {
            let dirty = self.dirty(&doc, cx);
            let found = (vault.docs.iter())
                .position(|known| known.id == doc.id && known.key == doc.key)
                .or_else(|| vault.docs.iter().position(|known| known.id == doc.id));
            match found {
                Some(at) if vault.docs[at].version() == doc.version() => {
                    self.follow_key(&vault.docs[at].key);
                }
                Some(at) if dirty => {
                    let theirs = std::mem::replace(&mut vault.docs[at], doc);
                    self.conflict = Some(theirs);
                }
                Some(at) => {
                    let key = vault.docs[at].key.clone();
                    self.follow_key(&key);
                    self.page = None;
                    self.history = None;
                    self.conflict = None;
                }
                None => {}
            }
        }

        self.vault = vault;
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
            Ok(Conflict(theirs)) => self.conflict = Some(*theirs),
            Err(error) => self.note = Some(format!("{error:#}").into()),
        }
        cx.notify();
    }

    fn keep_mine(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Some(doc)) = (self.root.clone(), self.current().cloned()) else {
            return;
        };
        let Some(theirs) = self.conflict.take() else {
            return;
        };
        let actor = self.actor();
        let Some(page) = self.page.as_mut() else {
            return;
        };
        let edit = Edit {
            created: theirs.created.clone(),
            updated: theirs.updated.clone(),
            ..page.collect(&doc, cx)
        };

        match store::replace(&root, &theirs, edit, &actor) {
            Ok(saved) => {
                self.note = None;
                self.rekey(&doc.key, saved, cx);
            }
            Err(error) => self.failed(error, cx),
        }
    }

    fn take_theirs(&mut self, cx: &mut Context<Self>) {
        let Some(theirs) = self.conflict.take() else {
            return;
        };
        let old = self.open.clone().unwrap_or_default();
        self.page = None;
        self.history = None;
        self.rekey(&old, theirs, cx);
    }

    pub(super) fn render_conflict(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let shown = motion::presence(
            "kg-conflict",
            self.conflict.as_ref().map(|_| ()),
            window,
            cx,
        );

        motion::band(shown, |_| {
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
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child("The note changed on disk while you edited it. Keep your version or take the one on disk."),
                )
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
                                .label("Take theirs")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.take_theirs(cx))),
                        ),
                )
                .into_any_element()
        })
    }
}
