use std::path::Path;

use gpui_kit::{App, AppContext, Context, Window};
use serde::{Deserialize, Serialize};

use super::Chat;
use super::attach::{Attachment, Saved};
use crate::draft;

#[derive(Serialize, Deserialize)]
struct Draft {
    text: String,
    numbered: usize,
    attachments: Vec<Saved<'static>>,
    #[serde(default)]
    files: Vec<String>,
}

type Kept = Option<(Draft, Vec<Attachment>)>;

impl Chat {
    fn draft_key(&self) -> String {
        let (remote, harness, id) = self.key();
        format!("{remote}-{harness}-{id}")
    }

    pub(super) fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.draft_key();
        let Some(draft) = draft::load::<Draft>(&key, cx) else {
            return;
        };
        self.numbered = draft.numbered;
        self.attachments = draft
            .attachments
            .into_iter()
            .map(Attachment::revive)
            .collect();
        self.input
            .update(cx, |input, cx| input.set_value(draft.text, window, cx));
        if let Some(path) = draft::path(&key, cx).filter(|_| !draft.files.is_empty()) {
            self.revive(&path, draft.files, cx);
        }
    }

    fn revive(&mut self, path: &Path, files: Vec<String>, cx: &mut Context<Self>) {
        let folder = path.with_extension("");
        self.reviving.clone_from(&files);
        let loaded = cx.background_spawn(async move {
            files
                .into_iter()
                .filter_map(|file| {
                    let bytes = std::fs::read(folder.join(&file)).ok()?;
                    let saved = serde_json::from_slice(&bytes).ok()?;
                    let mut attachment = Attachment::revive(saved);
                    attachment.file = file;

                    Some(attachment)
                })
                .collect::<Vec<_>>()
        });

        cx.spawn(async move |this, cx| {
            let loaded = loaded.await;
            let _ = this.update(cx, |this, cx| {
                this.reviving.clear();
                this.attachments.splice(0..0, loaded);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn keep(&mut self, cx: &mut Context<Self>) {
        if self.unborn() {
            return;
        }
        let Some(path) = draft::path(&self.draft_key(), cx) else {
            return;
        };

        self.kept = draft::soon(cx, Self::snapshot, move |kept| store(&path, kept));
    }

    fn snapshot(&self, cx: &App) -> Kept {
        let text = self.input.read(cx).value().to_string();
        let files: Vec<_> = (self.reviving.iter())
            .chain(self.attachments.iter().map(|attachment| &attachment.file))
            .cloned()
            .collect();
        if text.trim().is_empty() && files.is_empty() {
            return None;
        }

        let draft = Draft {
            text,
            numbered: self.numbered,
            attachments: Vec::new(),
            files,
        };

        Some((draft, self.attachments.clone()))
    }
}

fn store(path: &Path, kept: Kept) {
    let folder = path.with_extension("");
    let (draft, attachments) = kept.unzip();
    for attachment in attachments.iter().flatten() {
        let path = folder.join(&attachment.file);
        if !path.exists() {
            draft::write(&path, Some(attachment.saved()));
        }
    }

    prune(&folder, draft.as_ref().map_or(&[], |draft| &draft.files));
    draft::write(path, draft);
}

fn prune(folder: &Path, files: &[String]) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };

    for entry in entries.flatten() {
        let name = entry.file_name();
        if files.iter().any(|file| name == file.as_str()) {
            continue;
        }
        if let Err(error) = std::fs::remove_file(entry.path()) {
            log::warn!("cannot remove a draft attachment: {error}");
        }
    }
    if files.is_empty()
        && let Err(error) = std::fs::remove_dir(folder)
    {
        log::warn!("cannot remove a draft folder: {error}");
    }
}
