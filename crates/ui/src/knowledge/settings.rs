use std::path::PathBuf;
use std::time::Duration;

use atrix_client::Remote;
use atrix_client::replica::remote_folders;
use atrix_client::vaults::{self, META, Tools};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, AnyElement, Context, SharedString, Task, Window, div, rgba};

use super::borrow::{keep, offline, release, unkept};
use crate::menu::Dropdown;
use crate::motion;
use crate::style::Palette;

const DISARM: Duration = Duration::from_secs(4);

pub struct VaultSettings {
    root: Option<PathBuf>,
    remote: Option<Remote>,
    armed: Option<(String, Task<()>)>,
    busy: Option<String>,
    failure: Option<SharedString>,
}

struct Row {
    vault: vaults::Vault,
    remote: bool,
    skills: Option<bool>,
    mcp: Option<bool>,
}

impl VaultSettings {
    pub fn new(root: Option<PathBuf>) -> Self {
        VaultSettings {
            root,
            remote: None,
            armed: None,
            busy: None,
            failure: None,
        }
    }

    pub fn set_remote(&mut self, remote: Option<Remote>) {
        self.remote = remote;
    }

    fn rows(&self) -> Vec<Row> {
        let Some(root) = self.root.as_deref() else {
            return Vec::new();
        };
        let remote = remote_folders(root);
        let tools = Tools::load(root);

        vaults::list(root)
            .into_iter()
            .filter(|vault| vault.name != META)
            .map(|vault| {
                let kept = !remote.contains(&vault.name);
                let skills = (kept && vaults::has_skills(root, &vault.name))
                    .then(|| tools.skills.contains(&vault.id));
                let mcp = (kept && vaults::has_servers(root, &vault.name))
                    .then(|| tools.mcp.contains(&vault.id));

                Row {
                    remote: !kept,
                    skills,
                    mcp,
                    vault,
                }
            })
            .collect()
    }

    fn arm(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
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

    fn set_storage(&mut self, name: &str, remote: bool, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if !remote {
            self.armed = None;
            self.failure = keep(&root, name)
                .err()
                .map(|error| format!("{error:#}").into());
            cx.notify();
            return;
        }
        if !self.arm(&format!("storage/{name}"), cx) {
            return;
        }
        let Some(host) = self.remote.clone() else {
            self.failure = Some(unkept(name).into());
            cx.notify();
            return;
        };
        let label = name.to_owned();
        let runtime = cx.global::<crate::Runtime>().0.clone();
        let releasing = runtime.spawn(release(root, host, name.to_owned(), None));
        self.busy = Some(label.clone());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let done = releasing.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                this.failure = match done {
                    Ok(Ok(true)) => None,
                    Ok(Ok(false)) => Some(unkept(&label).into()),
                    Ok(Err(error)) => Some(format!("{error:#}").into()),
                    Err(_) => Some(offline(&label).into()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn set_tool(&mut self, id: &str, skills: bool, on: bool, cx: &mut Context<Self>) {
        let Some(root) = self.root.as_deref() else {
            return;
        };
        let mut tools = Tools::load(root);
        let list = if skills {
            &mut tools.skills
        } else {
            &mut tools.mcp
        };
        Tools::toggle(list, id, on);
        self.failure = tools
            .save(root)
            .err()
            .map(|error| format!("{error:#}").into());
        cx.notify();
    }

    fn render_storage(&self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let name = row.vault.name.clone();
        let view = cx.entity().downgrade();
        let busy = self.busy.as_deref() == Some(name.as_str());
        let remote = row.remote;
        let label = if remote {
            "On demand"
        } else {
            "On this device"
        };

        Button::new(SharedString::from(format!("kg-storage/{name}")))
            .small()
            .outline()
            .label(label)
            .loading(busy)
            .dropdown_caret(true)
            .cursor_pointer()
            .dropdown(Anchor::TopRight, move |menu, _, _| {
                [(false, "Keep on this device"), (true, "On demand")]
                    .into_iter()
                    .fold(menu, |menu, (choice, text)| {
                        let (view, name) = (view.clone(), name.clone());
                        menu.item(PopupMenuItem::new(text).checked(choice == remote).on_click(
                            move |_, _, cx| {
                                if choice != remote {
                                    let _ = view.update(cx, |this, cx| {
                                        this.set_storage(&name, choice, cx);
                                    });
                                }
                            },
                        ))
                    })
            })
            .into_any_element()
    }

    fn render_confirm(
        &self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = format!("storage/{name}");
        let armed = self.armed.as_ref().is_some_and(|(armed, _)| *armed == key);
        let shown = motion::presence(
            SharedString::from(format!("kg-storage-confirm/{name}")),
            armed.then_some(()),
            window,
            cx,
        );
        let name = name.to_owned();

        motion::slot(shown, |_| {
            let name = name.clone();
            Button::new(SharedString::from(format!("kg-storage-remove/{name}")))
                .danger()
                .small()
                .label("Remove local copy")
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.set_storage(&name, true, cx)))
                .into_any_element()
        })
        .into_any_element()
    }

    fn render_switch(
        &self,
        row: &Row,
        skills: bool,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.vault.id.clone();
        let kind = if skills { "skills" } else { "mcp" };

        h_flex()
            .justify_between()
            .items_center()
            .gap_6()
            .pt_0p5()
            .pb_2p5()
            .pl_4()
            .text_color(rgba(0xffffffb3))
            .child(if skills { "Skills" } else { "MCP servers" })
            .child(
                Switch::new(SharedString::from(format!("kg-{kind}/{id}")))
                    .checked(on)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        this.set_tool(&id, skills, *checked, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_row(&self, row: &Row, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let name = row.vault.name.clone();

        v_flex()
            .border_t_1()
            .border_color(rgba(0xffffff0d))
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_6()
                    .py_2p5()
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(self.render_confirm(&name, window, cx))
                            .child(self.render_storage(row, cx)),
                    ),
            )
            .children(row.skills.map(|on| self.render_switch(row, true, on, cx)))
            .children(row.mcp.map(|on| self.render_switch(row, false, on, cx)))
            .into_any_element()
    }
}

impl Render for VaultSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let rows = self.rows();
        let failure = motion::presence("kg-settings-failure", self.failure.clone(), window, cx);
        let danger = palette.danger;

        v_flex()
            .w_full()
            .child(
                div()
                    .px_3p5()
                    .rounded_lg()
                    .border_1()
                    .border_color(palette.selected)
                    .bg(palette.hover)
                    .overflow_hidden()
                    .child(
                        v_flex()
                            .mt(gpui_kit::px(-1.))
                            .children(rows.iter().map(|row| self.render_row(row, window, cx))),
                    ),
            )
            .child(motion::band(failure, |error| {
                div()
                    .pt_2()
                    .text_sm()
                    .text_color(danger)
                    .child(error.clone())
                    .into_any_element()
            }))
    }
}

pub fn section(remote: Option<Remote>, window: &mut Window, cx: &mut gpui_kit::App) -> AnyElement {
    let root = (cx.global::<crate::Profile>().data_dir.as_deref()).map(super::store::root);
    let view = window.use_keyed_state("settings-knowledge", cx, |_, _| VaultSettings::new(root));
    view.update(cx, |this, _| this.set_remote(remote));

    view.into_any_element()
}
