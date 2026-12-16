use atrix_client::Remote;
use atrix_client::remote::{Answers, Prompt, Trust, Workspace};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Disableable, Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, SharedString, Window, div, rems};

use super::Compose;
use crate::style::Palette;
use crate::workspace::MOBILE;
use crate::{menu, motion, spawn};

const HARNESSES: [&str; 2] = ["claude-code", "codex"];

#[derive(Clone, PartialEq)]
pub(super) enum Panel {
    Form(Option<String>),
    HostKey(String),
    Passphrase(String),
}

pub(super) struct Ssh {
    pub(super) list: Vec<Workspace>,
    pub(super) chosen: Option<String>,
    pub(super) busy: bool,
    panel: Option<Panel>,
    armed: bool,
    host: Entity<InputState>,
    user: Entity<InputState>,
    port: Entity<InputState>,
    root: Entity<InputState>,
    jump: Entity<InputState>,
    passphrase: Entity<InputState>,
}

impl Ssh {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Compose>) -> Self {
        Self {
            list: Vec::new(),
            chosen: None,
            busy: false,
            panel: None,
            armed: false,
            host: cx.new(|cx| menu::field("Host", window, cx)),
            user: cx.new(|cx| menu::field("User", window, cx)),
            port: cx.new(|cx| menu::field("22", window, cx)),
            root: cx.new(|cx| menu::field("/home/me/project", window, cx)),
            jump: cx.new(|cx| menu::field("Jump host", window, cx)),
            passphrase: cx.new(|cx| menu::field("Passphrase", window, cx).masked(true)),
        }
    }

    pub(super) fn current(&self) -> Option<&Workspace> {
        let chosen = self.chosen.as_deref()?;

        self.list.iter().find(|workspace| workspace.id == chosen)
    }
}

impl Compose {
    pub(super) fn local_host(&self) -> Option<Remote> {
        if MOBILE {
            return None;
        }

        self.places
            .iter()
            .find(|place| place.remote.local.is_some())
            .map(|place| place.remote.clone())
    }

    pub(super) fn allowed(&self, harnesses: &[String]) -> Vec<String> {
        harnesses
            .iter()
            .filter(|harness| {
                self.ssh.chosen.is_none() || HARNESSES.contains(&atrix_client::split(harness).0)
            })
            .cloned()
            .collect()
    }

    pub(super) fn load_workspaces(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.local_host() else {
            return;
        };

        let listed = spawn(cx, async move { host.workspaces().await });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(list)) = listed.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.ssh.list = list;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn leave_workspace(&mut self) {
        self.ssh.chosen = None;
        self.ssh.panel = None;
        self.ssh.armed = false;
    }

    pub(super) fn pick_workspace(&mut self, id: String, cx: &mut Context<Self>) {
        let local = self
            .places
            .iter()
            .position(|place| place.remote.local.is_some());
        self.ssh.chosen = Some(id);
        self.ssh.panel = None;
        self.ssh.armed = false;
        self.note = None;
        self.typing_path = false;
        if let Some(local) = local
            && local != self.place
        {
            self.pick_place(local, cx);
        } else if let super::Harnesses::Ready(list) = &self.harnesses {
            let allowed = self.allowed(list);
            let keep = self
                .harness
                .clone()
                .filter(|harness| allowed.contains(harness));
            self.harness = keep.or_else(|| allowed.first().cloned());
        }

        self.connect_workspace(Answers::default(), cx);
    }

    pub(super) fn open_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fill_form(None, window, cx);
    }

    fn edit_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editing = self.ssh.current().cloned();
        self.fill_form(editing, window, cx);
    }

    fn fill_form(
        &mut self,
        editing: Option<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let port = editing
            .as_ref()
            .and_then(|workspace| workspace.port)
            .map(|port| port.to_string())
            .unwrap_or_default();
        let values = [
            (
                &self.ssh.host,
                editing.as_ref().map(|workspace| workspace.host.clone()),
            ),
            (
                &self.ssh.user,
                editing.as_ref().map(|workspace| workspace.user.clone()),
            ),
            (&self.ssh.port, Some(port)),
            (
                &self.ssh.root,
                editing.as_ref().map(|workspace| workspace.root.clone()),
            ),
            (
                &self.ssh.jump,
                editing.as_ref().map(|workspace| workspace.jump.clone()),
            ),
        ];
        for (input, value) in values {
            let value = value.unwrap_or_default();
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        self.ssh.panel = Some(Panel::Form(editing.map(|workspace| workspace.id)));
        self.ssh.armed = false;
        self.note = None;
        self.ssh.host.update(cx, |host, cx| host.focus(window, cx));
        cx.notify();
    }

    fn close_panel(&mut self, cx: &mut Context<Self>) {
        self.ssh.panel = None;
        cx.notify();
    }

    fn save_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.local_host() else {
            return;
        };
        let value = |input: &Entity<InputState>, cx: &Context<Self>| {
            input.read(cx).value().trim().to_owned()
        };
        let port = value(&self.ssh.port, cx);
        let port = match port.as_str() {
            "" => None,
            text => match text.parse() {
                Ok(port) => Some(port),
                Err(_) => {
                    self.note = Some("The port is not a number; enter one like 22.".into());
                    cx.notify();
                    return;
                }
            },
        };
        let id = match &self.ssh.panel {
            Some(Panel::Form(Some(id))) => id.clone(),
            _ => String::new(),
        };
        let wanted = Workspace {
            id,
            host: value(&self.ssh.host, cx),
            user: value(&self.ssh.user, cx),
            port,
            root: value(&self.ssh.root, cx),
            jump: value(&self.ssh.jump, cx),
            connected: false,
        };
        self.ssh.busy = true;
        self.note = None;
        cx.notify();

        let added = spawn(cx, async move { host.add_workspace(&wanted).await });
        cx.spawn(async move |this, cx| {
            let Ok(added) = added.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.ssh.busy = false;
                match added {
                    Ok(workspace) => {
                        this.ssh.list.retain(|known| known.id != workspace.id);
                        this.ssh.list.push(workspace.clone());
                        this.pick_workspace(workspace.id, cx);
                    }
                    Err(error) => this.note = Some(format!("{error:#}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_workspace(&mut self, cx: &mut Context<Self>) {
        let (Some(host), Some(id)) = (self.local_host(), self.ssh.chosen.clone()) else {
            return;
        };
        if !self.ssh.armed {
            self.ssh.armed = true;
            cx.notify();
            return;
        }
        self.ssh.busy = true;
        cx.notify();

        let removed = spawn(cx, {
            let id = id.clone();
            async move { host.remove_workspace(&id).await }
        });
        cx.spawn(async move |this, cx| {
            let Ok(removed) = removed.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.ssh.busy = false;
                match removed {
                    Ok(()) => {
                        this.ssh.list.retain(|known| known.id != id);
                        if this.ssh.chosen.as_deref() == Some(id.as_str()) {
                            this.leave_workspace();
                        }
                    }
                    Err(error) => {
                        this.ssh.armed = false;
                        this.note = Some(
                            format!("Cannot remove the workspace: {error:#}. Try again.").into(),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_root(
        &self,
        root: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let edit = Button::new("ssh-edit")
            .ghost()
            .xsmall()
            .icon(Icon::new(IconName::Pencil))
            .disabled(self.ssh.busy)
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.edit_form(window, cx)));

        h_flex()
            .gap_1()
            .px_1()
            .items_center()
            .text_xs()
            .child(Icon::new(IconName::Folder).size_3p5())
            .child(SharedString::from(root.to_owned()))
            .child(edit)
            .child(self.render_remove(window, cx))
            .into_any_element()
    }

    fn render_remove(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.ssh.busy;
        let shown = motion::presence("ssh-remove", Some(self.ssh.armed), window, cx);

        motion::slot(shown, |armed| {
            let button = Button::new(SharedString::from(format!("ssh-remove/{armed}")))
                .xsmall()
                .disabled(busy)
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.remove_workspace(cx)));
            if *armed {
                button.danger().label("Remove").into_any_element()
            } else {
                button
                    .ghost()
                    .icon(Icon::new(IconName::Trash))
                    .into_any_element()
            }
        })
        .into_any_element()
    }

    fn connect_workspace(&mut self, answers: Answers, cx: &mut Context<Self>) {
        let (Some(host), Some(workspace)) = (self.local_host(), self.ssh.current().cloned()) else {
            return;
        };
        self.ssh.busy = true;
        cx.notify();

        let id = workspace.id.clone();
        let asked = spawn(
            cx,
            async move { host.connect_workspace(&id, &answers).await },
        );
        cx.spawn(async move |this, cx| {
            let Ok(answer) = asked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.ssh.busy = false;
                if this.ssh.chosen.as_deref() == Some(workspace.id.as_str()) {
                    this.answered(&workspace, answer, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn answered(
        &mut self,
        workspace: &Workspace,
        answer: anyhow::Result<Option<Prompt>>,
        cx: &mut Context<Self>,
    ) {
        self.ssh.panel = None;
        self.note = None;
        let connected = matches!(answer, Ok(None));
        for known in &mut self.ssh.list {
            if known.id == workspace.id {
                known.connected = connected;
            }
        }

        match answer {
            Ok(None) => {}
            Ok(Some(Prompt::HostKey {
                fingerprint,
                changed: false,
            })) => self.ssh.panel = Some(Panel::HostKey(fingerprint)),
            Ok(Some(Prompt::HostKey { changed: true, .. })) => {
                self.note = Some(
                    format!(
                        "The host key of {} changed. Check ~/.ssh/known_hosts before you connect.",
                        workspace.host
                    )
                    .into(),
                );
            }
            Ok(Some(Prompt::Passphrase { key, wrong })) => {
                if wrong {
                    self.note = Some("The passphrase is wrong. Enter it again.".into());
                }
                self.ssh.panel = Some(Panel::Passphrase(key));
            }
            Err(error) => {
                self.note = Some(
                    format!(
                        "Cannot connect to {}: {error:#}. Check the host and try again.",
                        workspace.label()
                    )
                    .into(),
                );
            }
        }
        cx.notify();
    }

    fn trust(&mut self, fingerprint: String, always: bool, cx: &mut Context<Self>) {
        let answers = Answers {
            trust: Some(Trust {
                fingerprint,
                always,
            }),
            passphrase: None,
        };
        self.connect_workspace(answers, cx);
    }

    fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let passphrase = self.ssh.passphrase.read(cx).value().to_string();
        self.ssh
            .passphrase
            .update(cx, |input, cx| input.set_value("", window, cx));
        let answers = Answers {
            trust: None,
            passphrase: Some(passphrase),
        };
        self.connect_workspace(answers, cx);
    }

    pub(super) fn render_ssh(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let shown = motion::presence("compose-ssh", self.ssh.panel.clone(), window, cx);
        let busy = self.ssh.busy;

        motion::band(shown, |panel| match panel {
            Panel::Form(editing) => self.render_form(editing.is_some(), busy, window, cx),
            Panel::HostKey(fingerprint) => self.render_host_key(fingerprint, busy, cx),
            Panel::Passphrase(key) => self.render_passphrase(key, busy, window, cx),
        })
        .into_any_element()
    }

    fn render_form(
        &self,
        editing: bool,
        busy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let field = |input: &Entity<InputState>, width: f32, window: &mut Window| {
            div()
                .w(rems(width))
                .child(menu::input(input, window, cx, |input| input.xsmall()))
        };
        let root =
            div()
                .flex_1()
                .min_w_0()
                .child(menu::input(&self.ssh.root, window, cx, |input| {
                    input.xsmall()
                }));
        let save = Button::new("ssh-add")
            .primary()
            .xsmall()
            .label(if editing { "Save" } else { "Add" })
            .loading(busy)
            .disabled(busy)
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.save_workspace(cx)));

        h_flex()
            .gap_1()
            .px_1()
            .pt_1()
            .items_center()
            .child(Icon::new(IconName::Server).size_3p5())
            .child(field(&self.ssh.host, 8., window))
            .child(field(&self.ssh.user, 6., window))
            .child(field(&self.ssh.port, 3.5, window))
            .child(field(&self.ssh.jump, 7., window))
            .child(root)
            .child(save)
            .child(close_button("ssh-form-close", cx))
            .into_any_element()
    }

    fn render_host_key(&self, fingerprint: &str, busy: bool, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::of(cx);
        let always = fingerprint.to_owned();
        let once = fingerprint.to_owned();
        let shown = div()
            .min_w_0()
            .truncate()
            .text_color(palette.muted)
            .child(SharedString::from(fingerprint.to_owned()));
        let trust = Button::new("ssh-trust")
            .primary()
            .xsmall()
            .label("Trust")
            .loading(busy)
            .disabled(busy)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.trust(always.clone(), true, cx)));
        let trust_once = Button::new("ssh-trust-once")
            .ghost()
            .xsmall()
            .label("Trust once")
            .disabled(busy)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.trust(once.clone(), false, cx)));

        h_flex()
            .gap_2()
            .px_1()
            .pt_1()
            .items_center()
            .text_sm()
            .child(Icon::new(IconName::ShieldCheck).size_3p5())
            .child(div().flex_none().child("Unknown host key"))
            .child(shown)
            .child(trust)
            .child(trust_once)
            .child(close_button("ssh-key-close", cx))
            .into_any_element()
    }

    fn render_passphrase(
        &self,
        key: &str,
        busy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::of(cx);
        let name = key.rsplit(['/', '\\']).next().unwrap_or(key).to_owned();
        let label = div()
            .flex_none()
            .text_color(palette.muted)
            .child(SharedString::from(name));
        let field =
            div()
                .w(rems(14.))
                .child(menu::input(&self.ssh.passphrase, window, cx, |input| {
                    input.xsmall()
                }));
        let unlock = Button::new("ssh-unlock")
            .primary()
            .xsmall()
            .label("Unlock")
            .loading(busy)
            .disabled(busy)
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.unlock(window, cx)));

        h_flex()
            .gap_2()
            .px_1()
            .pt_1()
            .items_center()
            .text_sm()
            .child(Icon::new(IconName::KeyRound).size_3p5())
            .child(label)
            .child(field)
            .child(unlock)
            .child(close_button("ssh-pass-close", cx))
            .into_any_element()
    }
}

fn close_button(id: &'static str, cx: &mut Context<Compose>) -> Button {
    Button::new(id)
        .ghost()
        .xsmall()
        .icon(Icon::new(IconName::X))
        .cursor_pointer()
        .on_click(cx.listener(|this, _, _, cx| this.close_panel(cx)))
}
