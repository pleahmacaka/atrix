use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::{Icon, Sizable, Size, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, Context, Entity, Hsla, SharedString, Window, div};

use super::Workspace;
use super::devices::{Listing, Manage};
use super::preferences::{Filter, label, row};
use crate::style::Palette;
use crate::{Profile, Scanner};
use crate::{menu, motion};

impl Workspace {
    pub(super) fn render_devices(
        &self,
        filter: &Filter,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now = atrix_client::now();
        let manager = self.primary_trusted();

        let rows = (0..self.devices.len())
            .filter(|&index| self.visible(index))
            .filter(|&index| filter.admits(&self.devices[index].remote.name))
            .map(|index| {
                let device = &self.devices[index];
                let member = self.member(index);
                let trusted = member.is_none_or(|member| member.is_trusted(now));
                let status = match &device.listing {
                    Listing::Loading => "Connecting".to_owned(),
                    Listing::Failed(_) => "Offline".to_owned(),
                    Listing::Ready(sessions) => format!("{} sessions", sessions.len()),
                };
                let build = match &device.version {
                    Some(Some(version)) => {
                        let color = if version == env!("CARGO_PKG_VERSION") {
                            palette.muted
                        } else {
                            palette.danger
                        };
                        Some((format!("Atrix {version}"), color))
                    }
                    Some(None) => Some(("Outdated Atrix".to_owned(), palette.danger)),
                    None => None,
                };
                let detail = match (device.remote.local.is_some(), trusted, member) {
                    (true, true, _) => "This device, trusted".to_owned(),
                    (true, false, _) => "This device, new".to_owned(),
                    (false, true, _) => "Trusted".to_owned(),
                    (false, false, Some(member)) => {
                        let hours = member.trusted_at().saturating_sub(now).div_ceil(3600);
                        format!("New, trusted automatically in {hours} h")
                    }
                    (false, false, None) => "New".to_owned(),
                };
                let id = device.remote.id.to_string();
                let renaming = self
                    .renaming
                    .as_ref()
                    .filter(|(target, _)| *target == id)
                    .map(|(_, input)| input.clone());

                let row = DeviceRow {
                    id: id.clone(),
                    name: device.remote.name.clone(),
                    link: device.remote.link(),
                    trusted,
                    detail: format!("{detail}. {status}"),
                    build,
                    renaming,
                    trust: manager && !trusted,
                    unpair: manager && index != 0,
                };

                (id, row)
            })
            .collect();
        let rows = motion::presence_list("devices", rows, window, cx);
        let note = motion::presence("device-note", self.device_note.clone(), window, cx);

        v_flex()
            .children(rows.iter().map(|phase| {
                motion::edge(div().child(motion::row(
                    phase,
                    device(&phase.value, palette, window, cx),
                )))
            }))
            .child(motion::band(note, |note| {
                div()
                    .py_2()
                    .text_sm()
                    .text_color(palette.muted)
                    .child(note.clone())
                    .into_any_element()
            }))
            .into_any_element()
    }

    pub(super) fn render_sync(
        &self,
        filter: &Filter,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pairing = cx.global::<Profile>().pairing.is_some()
            && self.remote.is_some()
            && filter.admits("Pair a device");
        let scanner = cx.has_global::<Scanner>();
        let invite = motion::presence("pairing-row", pairing.then_some(()), window, cx);
        let note = motion::presence("pairing-note", self.pairing_note.clone(), window, cx);

        v_flex()
            .child(motion::band(invite, |_| {
                row("Pair a device")
                    .child(
                        Button::new("pairing")
                            .small()
                            .outline()
                            .icon(Icon::new(IconName::QrCode))
                            .label("Show QR code")
                            .cursor_pointer()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.show_invite(window, cx)),
                            ),
                    )
                    .into_any_element()
            }))
            .child(
                self.keep(
                    filter,
                    "Add device",
                    v_flex()
                        .gap_3()
                        .py_3()
                        .child(label("Add device"))
                        .child(
                            h_flex()
                                .gap_2()
                                .when(super::MOBILE, |row| row.flex_wrap())
                                .child(
                                    menu::editable(&self.device_link)
                                        .flex_1()
                                        .when(super::MOBILE, |field| field.min_w_full())
                                        .child(Input::new(&self.device_link).with_size(
                                            if super::MOBILE {
                                                Size::Medium
                                            } else {
                                                Size::Small
                                            },
                                        )),
                                )
                                .when(scanner, |row| {
                                    row.child(
                                        Button::new("scan-device")
                                            .small()
                                            .when(super::MOBILE, |button| button.h_10().flex_1())
                                            .outline()
                                            .icon(Icon::new(IconName::ScanQrCode))
                                            .label("Scan")
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.scan(false, window, cx)
                                            })),
                                    )
                                })
                                .child(
                                    Button::new("add-device")
                                        .small()
                                        .when(super::MOBILE, |button| button.h_10().flex_1())
                                        .outline()
                                        .icon(Icon::new(IconName::Plus))
                                        .label("Add")
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.add_device(window, cx)
                                        })),
                                ),
                        )
                        .when(!note.is_empty(), |column| {
                            column.child(motion::band(note, |note| {
                                div()
                                    .text_sm()
                                    .text_color(palette.muted)
                                    .child(note.clone())
                                    .into_any_element()
                            }))
                        }),
                    window,
                    cx,
                ),
            )
            .into_any_element()
    }
}

fn device(
    row: &DeviceRow,
    palette: &Palette,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let key = |part: &str| SharedString::from(format!("device-{part}/{}", row.id));
    let shield = motion::presence(key("shield"), Some(row.trusted), window, cx);
    let name = motion::presence(
        key("name"),
        Some((row.name.clone(), row.renaming.clone())),
        window,
        cx,
    );
    let detail = motion::presence(key("detail"), Some(row.detail.clone()), window, cx);
    let build = motion::presence(key("build"), row.build.clone(), window, cx);
    let trust = motion::presence(key("trust"), row.trust.then_some(()), window, cx);
    let unpair = motion::presence(key("unpair"), row.unpair.then_some(()), window, cx);
    let (live, muted) = (palette.live, palette.muted);
    let link = row.link.clone();

    h_flex()
        .id(key("row"))
        .context_menu(move |popup, _, _| {
            popup.item(menu::copy("Copy device link", IconName::Link, link.clone()))
        })
        .w_full()
        .gap_3()
        .py_3()
        .items_center()
        .child(motion::slot(shield, |&trusted| {
            Icon::new(if trusted {
                IconName::ShieldCheck
            } else {
                IconName::Shield
            })
            .size_5()
            .text_color(if trusted { live } else { muted })
            .into_any_element()
        }))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(motion::band(name, |(name, renaming)| match renaming {
                    Some(input) => rename(input, cx),
                    None => div()
                        .truncate()
                        .child(SharedString::from(name.clone()))
                        .into_any_element(),
                }))
                .child(motion::band(detail, |detail| {
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(SharedString::from(detail.clone()))
                        .into_any_element()
                }))
                .child(motion::band(build, |(text, color)| {
                    div()
                        .text_sm()
                        .text_color(*color)
                        .child(SharedString::from(text.clone()))
                        .into_any_element()
                })),
        )
        .child(
            h_flex()
                .flex_none()
                .gap_1()
                .when(!trust.is_empty(), |actions| {
                    actions.child(motion::slot(trust, |_| {
                        Button::new("trust")
                            .small()
                            .outline()
                            .label("Trust")
                            .cursor_pointer()
                            .on_click(on_device(&row.id, cx, |this, index, _, cx| {
                                this.manage(Manage::Trust, index, cx)
                            }))
                            .into_any_element()
                    }))
                })
                .child(
                    Button::new("rename")
                        .small()
                        .ghost()
                        .icon(Icon::new(IconName::Pencil))
                        .tooltip("Rename")
                        .cursor_pointer()
                        .on_click(on_device(&row.id, cx, |this, index, window, cx| {
                            this.start_rename(index, window, cx)
                        })),
                )
                .when(!unpair.is_empty(), |actions| {
                    actions.child(motion::slot(unpair, |_| {
                        Button::new("unpair")
                            .small()
                            .ghost()
                            .icon(Icon::new(IconName::Unlink))
                            .tooltip("Unpair")
                            .cursor_pointer()
                            .on_click(on_device(&row.id, cx, |this, index, _, cx| {
                                this.manage(Manage::Unpair, index, cx)
                            }))
                            .into_any_element()
                    }))
                }),
        )
        .into_any_element()
}

fn rename(input: &Entity<InputState>, cx: &mut Context<Workspace>) -> AnyElement {
    h_flex()
        .gap_2()
        .child(
            menu::editable(input)
                .flex_1()
                .child(Input::new(input).small()),
        )
        .child(
            Button::new("save")
                .small()
                .primary()
                .label("Save")
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| this.finish_rename(window, cx))),
        )
        .child(
            Button::new("cancel")
                .small()
                .ghost()
                .label("Cancel")
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.renaming = None;
                    cx.notify();
                })),
        )
        .into_any_element()
}

fn on_device(
    id: &str,
    cx: &mut Context<Workspace>,
    act: impl Fn(&mut Workspace, usize, &mut Window, &mut Context<Workspace>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let id = id.to_owned();

    cx.listener(move |this, _: &ClickEvent, window, cx| {
        let index = this
            .devices
            .iter()
            .position(|device| device.remote.id.to_string() == id);
        if let Some(index) = index {
            act(this, index, window, cx);
        }
    })
}

#[derive(Clone)]
struct DeviceRow {
    id: String,
    name: String,
    link: String,
    trusted: bool,
    detail: String,
    build: Option<(String, Hsla)>,
    renaming: Option<Entity<InputState>>,
    trust: bool,
    unpair: bool,
}
