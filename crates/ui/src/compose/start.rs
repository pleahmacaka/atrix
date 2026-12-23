use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use atrix_client::SessionEntry;
use atrix_client::remote::Workspace;
use futures::channel::oneshot;
use gpui_kit::{Context, SharedString, Window};

use super::{Compose, ComposeEvent};
use crate::chat::Birth;
use crate::mention::Target;
use crate::settings::Settings;
use crate::{options, spawn};

const FAILED: &str = "Cannot start a session. Check the folder path and try again.";

static SERIAL: AtomicUsize = AtomicUsize::new(0);

pub struct Start {
    pub place: usize,
    pub entry: SessionEntry,
    pub text: String,
    pub mentions: Vec<Target>,
    pub birth: RefCell<Option<Birth>>,
}

fn unborn(harness: &str, folder: &str, workspace: Option<Workspace>) -> SessionEntry {
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);

    SessionEntry {
        harness: harness.to_owned(),
        id: format!("new-{serial}"),
        cwd: PathBuf::from(folder),
        title: None,
        updated_at: None,
        open: false,
        live: false,
        embeds: false,
        remote: workspace.map(Box::new),
    }
}

impl Compose {
    pub(super) fn start(&mut self, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().to_string();
        let text = typed.trim().to_owned();
        let workspace = self.ssh.current().cloned();
        let folder = match &workspace {
            Some(workspace) => Some(workspace.root.clone()),
            None => self.folder.clone(),
        };
        let (Some(harness), Some(folder), Some(place)) =
            (self.harness.clone(), folder, self.places.get(self.place))
        else {
            return;
        };
        if (text.is_empty() && !self.calling) || self.busy || self.ssh.busy {
            return;
        }

        let remote = place.remote.clone();
        let place = self.place;
        let mentions = self.mentions.clone();
        let options = self.options(cx);
        let config = options::chosen(&options);
        let mcp = Settings::get(cx).atrix_mcp;
        let entry = unborn(&harness, &folder, workspace.clone());
        self.note = None;
        self.sent.clone_from(&typed);

        let ssh = workspace.map(|workspace| workspace.id);
        let connected = ssh.is_some();
        let created = spawn(cx, async move {
            remote
                .create(&harness, &folder, &config, mcp, ssh.as_deref())
                .await
        });
        let mut start = Start {
            place,
            entry,
            text,
            mentions,
            birth: RefCell::default(),
        };
        // a call needs the room before it can listen
        self.busy = self.calling;
        let born = (!self.calling).then(|| {
            let (born, made) = oneshot::channel();
            self.mentions.clear();
            cx.emit(ComposeEvent::Started(Box::new(Start {
                entry: start.entry.clone(),
                text: start.text.clone(),
                mentions: start.mentions.clone(),
                birth: RefCell::new(Some(Birth { made, options })),
                ..start
            })));

            born
        });
        cx.notify();

        cx.spawn(async move |this, cx| {
            let Ok(created) = created.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                match (created, born) {
                    (Ok(entry), Some(born)) => {
                        let _ = born.send(entry);
                    }
                    (Ok(entry), None) => {
                        this.busy = false;
                        this.mentions.clear();
                        start.entry = entry;
                        cx.emit(ComposeEvent::Started(Box::new(start)));
                        if std::mem::take(&mut this.calling) {
                            cx.emit(ComposeEvent::Call);
                        }
                    }
                    (Err(error), born) => {
                        log::warn!("cannot start a session: {error:#}");
                        this.busy = false;
                        this.calling = false;
                        this.note = Some(if connected {
                            format!("Cannot start the session: {error:#}. Connect again and retry.")
                                .into()
                        } else {
                            SharedString::from(FAILED)
                        });
                        if born.is_some() {
                            this.mentions.extend(start.mentions);
                            this.lost = Some(typed);
                            cx.emit(ComposeEvent::Refused(place, Box::new(start.entry)));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn call(&mut self, cx: &mut Context<Self>) {
        self.calling = true;
        self.start(cx);
        self.calling &= self.busy;
    }

    pub fn recover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lost) = self.lost.take() else {
            return;
        };
        self.input.update(cx, |input, cx| {
            let typed = input.value().to_string();
            let text = if typed.trim().is_empty() {
                lost
            } else {
                format!("{lost}\n{typed}")
            };
            input.set_value(text, window, cx);
        });
        self.keep(cx);
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sent = std::mem::take(&mut self.sent);
        self.input.update(cx, |input, cx| {
            let typed = input.value();
            let rest = typed.strip_prefix(sent.as_str()).unwrap_or(&typed);
            input.set_value(rest.trim_start().to_owned(), window, cx);
        });
        self.keep(cx);
    }
}
