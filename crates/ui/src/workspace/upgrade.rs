use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::shimmer::ShimmerText;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, SharedString, WeakEntity, Window, div, rems};

use super::{Workspace, outdated, titlebar};
use crate::settings::Settings;
use crate::style::Palette;
use crate::{Runtime, motion, update};

const UPDATE_CHECK: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone)]
pub(super) enum Upgrade {
    Ready(SharedString),
    Installing,
    Installed(SharedString),
    Failed(SharedString),
}

impl Workspace {
    pub(super) fn check_updates(cx: &mut Context<Self>) {
        let runtime = cx.global::<Runtime>().0.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let latest = match runtime.spawn_blocking(update::latest).await {
                    Ok(Ok(latest)) => latest,
                    Ok(Err(error)) => {
                        log::info!("cannot check for updates: {error:#}");
                        None
                    }
                    _ => None,
                };
                let alive = this.update(cx, |this, cx| {
                    if let Some(version) = latest
                        && matches!(this.upgrade, None | Some(Upgrade::Failed(_)))
                    {
                        this.upgrade = Some(Upgrade::Ready(version.into()));
                        if Settings::get(cx).auto_update {
                            this.install_update(false, cx);
                        }
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(UPDATE_CHECK).await;
            }
        })
        .detach();
    }

    pub(super) fn render_upgrade(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let current = self.upgrade.clone().map(|upgrade| ((), upgrade));
        let banners = motion::presence_by("upgrade", current, window, cx);

        (!banners.is_empty()).then(|| {
            motion::band(banners, |upgrade| self.render_banner(upgrade, window, cx))
                .into_any_element()
        })
    }

    fn render_banner(
        &self,
        upgrade: &Upgrade,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent = cx.theme().primary;
        let palette = Palette::of(cx);
        let (text, clickable, tooltip) = match upgrade {
            Upgrade::Ready(version) => (
                SharedString::from(format!("Update to {version}")),
                true,
                None,
            ),
            Upgrade::Installing => (SharedString::from("Installing update"), false, None),
            Upgrade::Installed(version) => (
                SharedString::from(format!("Restart for {version}")),
                true,
                None,
            ),
            Upgrade::Failed(error) => (
                SharedString::from("Retry update"),
                true,
                Some(error.clone()),
            ),
        };
        let installing = matches!(upgrade, Upgrade::Installing);
        let label = motion::slot(
            motion::presence("upgrade-text", Some((text, installing)), window, cx),
            |(text, installing)| {
                if *installing {
                    ShimmerText::new(text.clone()).into_any_element()
                } else {
                    div().child(text.clone()).into_any_element()
                }
            },
        );
        let banner = h_flex()
            .id("upgrade")
            .gap_2()
            .px_3()
            .h_8()
            .rounded_lg()
            .bg(accent.opacity(0.16))
            .text_sm()
            .text_color(accent.blend(palette.text.opacity(0.45)))
            .child(Icon::new(IconName::ArrowDown).size_3p5())
            .child(label)
            .when(clickable, |banner| {
                banner
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.upgrade_clicked(cx)))
            })
            .when_some(tooltip, |banner, tooltip| {
                banner.tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            });
        let lift = if clickable { 0.08 } else { 0. };

        motion::hovered("upgrade-hover", banner, window, cx, move |banner, t| {
            banner.bg(accent.opacity(0.16 + lift * t))
        })
        .into_any_element()
    }

    pub(super) fn upgrade_clicked(&mut self, cx: &mut Context<Self>) {
        match self.upgrade {
            Some(Upgrade::Installed(_)) => cx.restart(),
            _ => self.install_update(true, cx),
        }
    }

    fn install_update(&mut self, restart: bool, cx: &mut Context<Self>) {
        if !matches!(self.upgrade, Some(Upgrade::Ready(_) | Upgrade::Failed(_))) {
            return;
        }

        self.upgrade = Some(Upgrade::Installing);
        cx.notify();
        let installed = cx.global::<Runtime>().0.spawn_blocking(update::download);
        cx.spawn(async move |this, cx| {
            let installed = installed
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("The update stopped unexpectedly.")));
            let _ = this.update(cx, |this, cx| {
                match installed {
                    Ok(version) => {
                        this.upgrade = Some(Upgrade::Installed(version.into()));
                        if restart {
                            cx.restart();
                        }
                    }
                    Err(error) => {
                        log::warn!("cannot update: {error:#}");
                        this.upgrade = Some(Upgrade::Failed(format!("{error:#}").into()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Update,
    Busy,
    Restart,
    Retry,
}

pub(super) fn item(
    upgrade: &Upgrade,
    view: &WeakEntity<Workspace>,
    palette: &Palette,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let accent = cx.theme().primary;
    let (detail, action) = match upgrade {
        Upgrade::Ready(version) => (Some(version.clone()), Action::Update),
        Upgrade::Installing => (None, Action::Busy),
        Upgrade::Installed(version) => (Some(version.clone()), Action::Restart),
        Upgrade::Failed(error) => (Some(error.clone()), Action::Retry),
    };
    let actions = motion::presence("inbox-app-action", Some(action), window, cx);
    let muted = palette.muted;
    let view = view.clone();
    let side = motion::slot(actions, move |action| {
        let (name, tip) = match action {
            Action::Busy => {
                return div()
                    .text_xs()
                    .text_color(muted)
                    .child(ShimmerText::new("Downloading"))
                    .into_any_element();
            }
            Action::Update => (IconName::ArrowDown, "Update"),
            Action::Restart => (IconName::RotateCw, "Restart"),
            Action::Retry => (IconName::RotateCw, "Retry"),
        };
        let view = view.clone();
        outdated::icon("inbox-app".into(), name, tip)
            .on_click(move |_, _, cx| {
                let _ = view.update(cx, |this, cx| this.upgrade_clicked(cx));
            })
            .into_any_element()
    });
    let icon = div()
        .flex_none()
        .size(rems(1.5))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(accent.opacity(0.16))
        .text_color(accent.blend(palette.text.opacity(0.45)))
        .child(Icon::new(IconName::ArrowDown).size_3p5());

    titlebar::entry(
        icon.into_any_element(),
        "Atrix update".into(),
        titlebar::detail("inbox-app-detail".into(), detail, palette, window, cx),
        Some(side.into_any_element()),
    )
}
