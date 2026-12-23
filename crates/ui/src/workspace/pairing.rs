use atrix_client::{Member, UNPAIRED};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Icon, Sizable, Size, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Entity, Hsla, SharedString, Window, div, rems,
};

use super::Workspace;
use super::devices::{Listing, Manage};
use super::preferences::{Filter, group, row};
use crate::style::Palette;
use crate::touch::Touch;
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
        let manager = self.trusted_here();
        let here = atrix_client::identity().map(|(id, _)| id);
        let renaming = |id: &str| {
            (self.renaming.as_ref())
                .filter(|(target, _)| target == id)
                .map(|(_, input)| input.clone())
        };

        let guests = (self.guests())
            .filter(|guest| filter.admits(&guest.name))
            .filter_map(|guest| {
                let id = guest.id()?;
                let this = here == Some(id);
                let (trusted, detail) = standing(Some(guest), this);
                let id = id.to_string();
                let row = DeviceRow {
                    name: guest.name.clone(),
                    trusted,
                    detail,
                    build: None,
                    renaming: renaming(&id),
                    trust: manager && !trusted,
                    unpair: manager || this,
                    id: id.clone(),
                };

                Some((id, row))
            });
        let rows = (0..self.devices.len())
            .filter(|&index| self.visible(index))
            .filter(|&index| filter.admits(&self.devices[index].remote.name))
            .map(|index| {
                let device = &self.devices[index];
                let (trusted, detail) = standing(self.member(index), device.remote.local.is_some());
                let status = match &device.listing {
                    _ if device.offline => "Offline".to_owned(),
                    Listing::Loading => "Connecting".to_owned(),
                    Listing::Failed(reason) if *reason == UNPAIRED => "Not paired".to_owned(),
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
                let id = device.remote.id.to_string();
                let row = DeviceRow {
                    id: id.clone(),
                    name: device.remote.name.clone(),
                    trusted,
                    detail: format!("{detail}. {status}"),
                    build,
                    renaming: renaming(&id),
                    trust: manager && !trusted,
                    unpair: manager && index != 0,
                };

                (id, row)
            })
            .chain(guests)
            .collect::<Vec<_>>();
        let open = !rows.is_empty() || self.device_note.is_some();
        let rows = motion::presence_list("devices", rows, window, cx);
        let note = motion::presence("device-note", self.device_note.clone(), window, cx);
        let list = v_flex()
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
            }));

        group("devices", open, palette, list, window, cx)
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
        let note = motion::presence("pairing-note", self.pairing_note.clone(), window, cx);
        let invite = row("Pair a device").child(
            Button::new("pairing")
                .small()
                .outline()
                .icon(Icon::new(IconName::QrCode))
                .label("Show QR code")
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| this.show_invite(window, cx))),
        );

        let adding = self.adding_device;
        let add = row("Add device").child(
            Button::new("adding-device")
                .small()
                .reach()
                .ghost()
                .icon(Icon::new(if adding { IconName::X } else { IconName::Plus }))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.adding_device = !this.adding_device;
                    if this.adding_device {
                        this.device_link
                            .update(cx, |input, cx| input.focus(window, cx));
                    }
                    cx.notify();
                })),
        );
        let admitted = filter.admits("Add device");

        v_flex()
            .child(group("sync-pair", pairing, palette, invite, window, cx))
            .child(group("sync-add", admitted, palette, add, window, cx))
            .child(group(
                "sync-link",
                admitted && adding,
                palette,
                v_flex()
                    .py_3()
                    .child(
                        h_flex()
                            .gap_2()
                            .when(super::MOBILE, |row| row.flex_wrap())
                            .child(
                                menu::editable(&self.device_link)
                                    .flex_1()
                                    .when(super::MOBILE, |field| field.min_w_full())
                                    .child(menu::input(&self.device_link, window, cx, |input| {
                                        input.with_size(if super::MOBILE {
                                            Size::Medium
                                        } else {
                                            Size::Small
                                        })
                                    })),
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
                    .child(motion::band(note, |note| {
                        div()
                            .pt_3()
                            .text_sm()
                            .text_color(palette.muted)
                            .child(note.clone())
                            .into_any_element()
                    })),
                window,
                cx,
            ))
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
    let name = motion::presence(key("name"), Some(row.name.clone()), window, cx);
    let detail = motion::presence(key("detail"), Some(row.detail.clone()), window, cx);
    let build = motion::presence(key("build"), row.build.clone(), window, cx);
    let trust = motion::presence(key("trust"), row.trust.then_some(()), window, cx);
    let unpair = motion::presence(key("unpair"), row.unpair.then_some(()), window, cx);
    let (live, muted) = (palette.live, palette.muted);

    h_flex()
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
                .child(motion::band(name, |name| {
                    let view = cx.entity().downgrade();
                    let name = menu::inline_name(
                        key("name-field"),
                        SharedString::from(name.clone()),
                        row.renaming.as_ref(),
                        rems(0.875),
                        move |_, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.renaming = None;
                                cx.notify();
                            });
                        },
                        cx,
                    );

                    h_flex().min_w_0().child(name).into_any_element()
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
                            .press()
                            .outline()
                            .label("Trust")
                            .cursor_pointer()
                            .on_click(on_device(&row.id, cx, |this, id, _, cx| {
                                this.manage(Manage::Trust, id.to_owned(), cx)
                            }))
                            .into_any_element()
                    }))
                })
                .child(
                    Button::new("rename")
                        .small()
                        .reach()
                        .ghost()
                        .icon(Icon::new(IconName::Pencil))
                        .tooltip("Rename")
                        .cursor_pointer()
                        .on_click(on_device(&row.id, cx, |this, id, window, cx| {
                            this.start_rename(id, window, cx)
                        })),
                )
                .when(!unpair.is_empty(), |actions| {
                    actions.child(motion::slot(unpair, |_| {
                        Button::new("unpair")
                            .small()
                            .reach()
                            .ghost()
                            .icon(Icon::new(IconName::Unlink))
                            .tooltip("Unpair")
                            .cursor_pointer()
                            .on_click(on_device(&row.id, cx, |this, id, _, cx| {
                                this.manage(Manage::Unpair, id.to_owned(), cx)
                            }))
                            .into_any_element()
                    }))
                }),
        )
        .into_any_element()
}

fn on_device(
    id: &str,
    cx: &mut Context<Workspace>,
    act: impl Fn(&mut Workspace, &str, &mut Window, &mut Context<Workspace>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let id = id.to_owned();

    cx.listener(move |this, _: &ClickEvent, window, cx| act(this, &id, window, cx))
}

fn standing(member: Option<&Member>, this: bool) -> (bool, String) {
    let now = atrix_client::now();
    let trusted = member.is_none_or(|member| member.is_trusted(now));
    let detail = match (this, trusted, member) {
        (true, true, _) => "This device, trusted".to_owned(),
        (true, false, _) => "This device, new".to_owned(),
        (false, true, _) => "Trusted".to_owned(),
        (false, false, Some(member)) => {
            let hours = member.trusted_at().saturating_sub(now).div_ceil(3600);
            format!("New, trusted automatically in {hours} h")
        }
        (false, false, None) => "New".to_owned(),
    };

    (trusted, detail)
}

#[derive(Clone)]
struct DeviceRow {
    id: String,
    name: String,
    trusted: bool,
    detail: String,
    build: Option<(String, Hsla)>,
    renaming: Option<Entity<InputState>>,
    trust: bool,
    unpair: bool,
}
