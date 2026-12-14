use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Sizable, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Window};

use super::Workspace;
use super::preferences::{Filter, group, row, value};
use crate::Profile;
use crate::motion;
use crate::settings::Settings;
use crate::style::Palette;

const DISARM: Duration = Duration::from_secs(4);

impl Workspace {
    pub(super) fn render_general(
        &self,
        filter: &Filter,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let device = self
            .remote
            .as_ref()
            .map(|remote| remote.name.clone())
            .unwrap_or_default();
        let user = cx.global::<Profile>().me.clone();
        let version = self.render_version(palette, window, cx);
        let about = v_flex()
            .child(self.keep(filter, "Version", version, window, cx))
            .child(self.keep(
                filter,
                "Device",
                row("Device").child(value(palette, device)),
                window,
                cx,
            ))
            .child(self.keep(
                filter,
                "User",
                row("User").child(value(palette, user)),
                window,
                cx,
            ));
        let about = group(
            "general-about",
            filter.any(&["Version", "Device", "User"]),
            palette,
            about,
            window,
            cx,
        );
        let reset = row("Reset settings").child(self.render_reset(palette, window, cx));

        v_flex()
            .child(about)
            .when(!super::MOBILE, |column| {
                let settings = Settings::get(cx);
                let (auto_update, background, atrix_mcp) = (
                    settings.auto_update,
                    settings.background,
                    settings.atrix_mcp,
                );
                let update = row("Update automatically").child(
                    Switch::new("auto-update")
                        .checked(auto_update)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, checked: &bool, window, cx| {
                            this.change(window, cx, |settings| settings.auto_update = *checked);
                        })),
                );
                let keep_running = row("Keep running in background").child(
                    Switch::new("background")
                        .checked(background)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, checked: &bool, window, cx| {
                            this.change(window, cx, |settings| settings.background = *checked);
                        })),
                );
                let mcp = row("Atrix MCP").child(
                    Switch::new("atrix-mcp")
                        .checked(atrix_mcp)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, checked: &bool, window, cx| {
                            this.change(window, cx, |settings| settings.atrix_mcp = *checked);
                        })),
                );
                let setup = row("Setup").child(
                    Button::new("setup")
                        .small()
                        .label("Run again")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            let remote = this.remote.clone();
                            if let Err(error) = crate::onboarding::open(cx, remote, true, None) {
                                log::warn!("cannot open setup: {error:#}");
                            }
                        })),
                );
                let lifecycle = v_flex()
                    .child(self.keep(filter, "Update automatically", update, window, cx))
                    .child(self.keep(
                        filter,
                        "Keep running in background",
                        keep_running,
                        window,
                        cx,
                    ))
                    .child(self.keep(filter, "Atrix MCP", mcp, window, cx));
                let lifecycle_open = filter.any(&[
                    "Update automatically",
                    "Keep running in background",
                    "Atrix MCP",
                ]);

                column
                    .child(group(
                        "general-setup",
                        filter.admits("Setup"),
                        palette,
                        setup,
                        window,
                        cx,
                    ))
                    .child(group(
                        "general-lifecycle",
                        lifecycle_open,
                        palette,
                        lifecycle,
                        window,
                        cx,
                    ))
            })
            .child(group(
                "general-reset",
                filter.admits("Reset settings"),
                palette,
                reset,
                window,
                cx,
            ))
            .into_any_element()
    }

    fn render_reset(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let armed = self.reset_armed.is_some();
        let shown = motion::presence("settings-reset", Some(armed), window, cx);
        let danger = palette.danger;

        motion::slot(shown, |armed| {
            let button = Button::new(if *armed { "reset-confirm" } else { "reset" })
                .small()
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| this.reset_clicked(window, cx)));
            let button = if *armed {
                button.danger().label("Confirm reset")
            } else {
                button.ghost().text_color(danger).label("Reset")
            };

            button.into_any_element()
        })
        .into_any_element()
    }

    fn reset_clicked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.reset_armed.take().is_none() {
            self.reset_armed = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DISARM).await;
                let _ = this.update(cx, |this, cx| {
                    this.reset_armed = None;
                    cx.notify();
                });
            }));
            return;
        }

        self.change(window, cx, Settings::reset);
        let settings = Settings::get(cx).clone();
        let sliders = [
            (&self.opacity, settings.opacity),
            (&self.grain, settings.grain),
            (&self.ui_scale, settings.ui_scale()),
            (&self.text_scale, settings.text_scale()),
        ];
        for (slider, level) in sliders {
            slider.update(cx, |state, cx| state.set_value(level * 100., window, cx));
        }
        self.reset_sidebar(window, cx);
    }
}
