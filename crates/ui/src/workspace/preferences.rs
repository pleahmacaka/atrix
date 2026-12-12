use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::color_picker::ColorPicker;
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::slider::{Slider, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Colorize, Icon, Sizable, Size, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, SharedString, Window, div, px, rems, rgb};

use super::{Listing, Manage, Page, Workspace, header};
use crate::invite::{Invite, Paired};
use crate::settings::Settings;
use crate::style::Palette;
use crate::{Profile, Scanner};
use crate::{menu, motion};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    About,
    Devices,
    Sync,
    Appearance,
    Agents,
}

const SECTIONS: [(Section, IconName, &str); 5] = [
    (Section::About, IconName::Info, "About"),
    (Section::Agents, IconName::Bot, "Agents"),
    (Section::Devices, IconName::Monitor, "Devices"),
    (Section::Sync, IconName::ArrowLeftRight, "Sync"),
    (Section::Appearance, IconName::Palette, "Appearance"),
];

impl Workspace {
    pub(crate) fn change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Settings),
    ) {
        let settings = cx.global_mut::<Settings>();
        edit(settings);
        let settings = settings.clone();

        settings.save(cx.global::<Profile>().data_dir.as_ref());
        crate::style::apply_theme(&settings, cx);
        cx.set_reduce_motion(!settings.motion);
        window.set_background_appearance(settings.background());
        cx.refresh_windows();
    }

    pub(crate) fn set_accent(
        &mut self,
        color: Option<gpui_kit::Hsla>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.accent.update(cx, |state, cx| match color {
            Some(color) => state.set_value(color, window, cx),
            None => state.clear_value(window, cx),
        });
        self.change(window, cx, |settings| {
            settings.accent = color.map(|color| color.to_hex());
        });
    }

    fn show_invite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(remote) = self.remote.clone() else {
            return;
        };

        let invite = cx.new(|cx| Invite::new(remote, cx));
        cx.subscribe_in(&invite, window, |_, _, _: &Paired, window, cx| {
            window.close_dialog(cx);
        })
        .detach();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .bg(Palette::new(None).panel)
                .title("Pair a device")
                .entrance(DialogEntrance::FadeSlide)
                .w(px(400.))
                .child(invite.clone())
        });
    }

    pub(super) fn render_settings(
        &self,
        section: Section,
        back: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = Palette::of(cx);
        let title = SECTIONS
            .iter()
            .find(|(id, ..)| *id == section)
            .map_or("Settings", |(_, _, label)| *label);

        if back && !self.section_open {
            return v_flex()
                .size_full()
                .child(header(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("back")
                                .ghost()
                                .small()
                                .icon(Icon::new(IconName::ArrowLeft))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.show(Page::Home, cx))),
                        )
                        .child(div().font_semibold().child("Settings")),
                ))
                .child(v_flex().px_2().gap_0p5().children(SECTIONS.iter().map(
                    |&(id, icon, label)| {
                        h_flex()
                            .id(label)
                            .gap_3()
                            .px_3()
                            .h_12()
                            .rounded_lg()
                            .active(|row| row.bg(palette.hover))
                            .child(Icon::new(icon).size_5().text_color(palette.muted))
                            .child(div().flex_1().child(label))
                            .child(
                                Icon::new(IconName::ChevronRight)
                                    .size_4()
                                    .text_color(palette.muted),
                            )
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.section_open = true;
                                this.serial += 1;
                                this.show(Page::Settings(id), cx);
                            }))
                    },
                )));
        }

        let nav = v_flex()
            .flex_none()
            .w_48()
            .p_2()
            .gap_0p5()
            .children(SECTIONS.iter().map(|&(id, icon, label)| {
                h_flex()
                    .id(label)
                    .gap_2p5()
                    .px_2()
                    .h_8()
                    .rounded_lg()
                    .text_sm()
                    .relative()
                    .child(motion::highlight(
                        "selection",
                        id == section,
                        palette.selected,
                    ))
                    .hover(|row| row.bg(palette.hover))
                    .child(Icon::new(icon).size_4().text_color(palette.muted))
                    .child(label)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.show(Page::Settings(id), cx)))
            }));

        let body = match section {
            Section::About => self.render_about(&palette, cx),
            Section::Devices => self.render_devices(&palette, cx),
            Section::Sync => self.render_sync(&palette, cx),
            Section::Appearance => self.render_appearance(&palette, cx),
            Section::Agents => self.render_agents_section(&palette, cx),
        };

        v_flex()
            .size_full()
            .child(header(
                h_flex()
                    .gap_2()
                    .when(back, |row| {
                        row.child(
                            Button::new("back")
                                .ghost()
                                .small()
                                .icon(Icon::new(IconName::ArrowLeft))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.section_open = false;
                                    this.serial += 1;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        div()
                            .font_semibold()
                            .child(if back { title } else { "Settings" }),
                    ),
            ))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .when(!back, |row| row.child(nav))
                    .child(
                        v_flex()
                            .id("settings-body")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .when(back, |body| body.px_4())
                            .when(!back, |body| body.px_6())
                            .pb_6()
                            .child(motion::rise(
                                v_flex()
                                    .w_full()
                                    .max_w(rems(40.))
                                    .when(!back, |column| {
                                        column
                                            .child(div().pt_2().pb_1().font_semibold().child(title))
                                    })
                                    .child(body),
                                ("settings-section", section as usize),
                            )),
                    ),
            )
    }

    fn render_about(&self, palette: &Palette, cx: &Context<Self>) -> AnyElement {
        let device = self
            .remote
            .as_ref()
            .map(|remote| remote.name.clone())
            .unwrap_or_default();
        let user = cx.global::<Profile>().me.clone();

        v_flex()
            .child(row(palette, "Version", None).child(value(palette, env!("CARGO_PKG_VERSION"))))
            .child(row(palette, "Device", None).child(value(palette, device)))
            .child(row(palette, "User", None).child(value(palette, user)))
            .into_any_element()
    }

    fn render_devices(&self, palette: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let now = atrix_client::now();
        let manager = self.primary_trusted();

        let rows = (0..self.devices.len())
            .filter(|&index| self.visible(index))
            .map(|index| {
                let device = &self.devices[index];
                let member = self.member(index);
                let trusted = member.is_none_or(|member| member.is_trusted(now));
                let status = match &device.listing {
                    Listing::Loading => "Connecting".to_owned(),
                    Listing::Failed(_) => "Offline".to_owned(),
                    Listing::Ready(sessions) => format!("{} sessions", sessions.len()),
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
                let link = device.remote.link();

                let name = match renaming {
                    Some(input) => h_flex()
                        .gap_2()
                        .child(
                            menu::editable(&input)
                                .flex_1()
                                .child(Input::new(&input).small()),
                        )
                        .child(
                            Button::new(("save", index))
                                .small()
                                .primary()
                                .label("Save")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.finish_rename(window, cx)
                                })),
                        )
                        .child(
                            Button::new(("cancel", index))
                                .small()
                                .ghost()
                                .label("Cancel")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.renaming = None;
                                    cx.notify();
                                })),
                        )
                        .into_any_element(),
                    None => div()
                        .truncate()
                        .child(SharedString::from(device.remote.name.clone()))
                        .into_any_element(),
                };

                h_flex()
                    .id(("device", index))
                    .context_menu(move |popup, _, _| {
                        popup.item(menu::copy("Copy device link", IconName::Link, link.clone()))
                    })
                    .gap_3()
                    .py_3()
                    .items_center()
                    .child(
                        Icon::new(if trusted {
                            IconName::ShieldCheck
                        } else {
                            IconName::Shield
                        })
                        .size_5()
                        .text_color(if trusted {
                            palette.live
                        } else {
                            palette.muted
                        }),
                    )
                    .child(
                        v_flex().flex_1().min_w_0().child(name).child(
                            div()
                                .text_sm()
                                .text_color(palette.muted)
                                .child(SharedString::from(format!("{detail}. {status}"))),
                        ),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_1()
                            .when(manager && !trusted, |actions| {
                                actions.child(
                                    Button::new(("trust", index))
                                        .small()
                                        .outline()
                                        .label("Trust")
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.manage(Manage::Trust, index, cx)
                                        })),
                                )
                            })
                            .child(
                                Button::new(("rename", index))
                                    .small()
                                    .ghost()
                                    .icon(Icon::new(IconName::Pencil))
                                    .tooltip("Rename")
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.start_rename(index, window, cx)
                                    })),
                            )
                            .when(manager && index != 0, |actions| {
                                actions.child(
                                    Button::new(("unpair", index))
                                        .small()
                                        .ghost()
                                        .icon(Icon::new(IconName::Unlink))
                                        .tooltip("Unpair")
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.manage(Manage::Unpair, index, cx)
                                        })),
                                )
                            }),
                    )
            })
            .collect::<Vec<_>>();

        v_flex()
            .children(rows)
            .children(
                self.device_note
                    .clone()
                    .map(|note| motion::rise(
                        div().py_2().text_sm().text_color(palette.muted).child(note.clone()),
                        SharedString::from(format!("device-note/{note}")),
                    )),
            )
            .child(
                div()
                    .py_3()
                    .text_sm()
                    .text_color(palette.muted)
                    .child("A device added later starts as new. It becomes trusted when a trusted device approves it, or 12 hours after it was added. Only trusted devices can unpair other devices."),
            )
            .into_any_element()
    }

    fn render_sync(&self, palette: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let pairing = cx.global::<Profile>().pairing.is_some() && self.remote.is_some();
        let scanner = cx.has_global::<Scanner>();

        v_flex()
            .when(pairing, |column| {
                column.child(
                    row(
                        palette,
                        "Pair a device",
                        Some("Show a QR code and link that work once, for 5 minutes."),
                    )
                    .child(
                        Button::new("pairing")
                            .small()
                            .outline()
                            .icon(Icon::new(IconName::QrCode))
                            .label("Show QR code")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| this.show_invite(window, cx))),
                    ),
                )
            })
            .child(
                v_flex()
                    .gap_3()
                    .py_3()
                    .child(label(
                        palette,
                        "Add device",
                        Some("Paste the device link from another device. Both devices then list each other's sessions."),
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .when(super::MOBILE, |row| row.flex_wrap())
                            .child(
                                menu::editable(&self.device_link)
                                    .flex_1()
                                    .when(super::MOBILE, |field| field.min_w_full())
                                    .child(Input::new(&self.device_link).with_size(if super::MOBILE { Size::Medium } else { Size::Small })),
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
                    .children(
                        self.pairing_note
                            .clone()
                            .map(|note| motion::rise(
                                div().text_sm().text_color(palette.muted).child(note.clone()),
                                SharedString::from(format!("pairing-note/{note}")),
                            )),
                    ),
            )
            .into_any_element()
    }

    fn render_agents_section(&self, palette: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let list = self.agents();

        v_flex()
            .gap_3()
            .py_3()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(label(
                        palette,
                        "Agents on this device",
                        Some("Accounts and usage of installed agent CLIs."),
                    ))
                    .child(
                        Button::new("agents-refresh")
                            .small()
                            .ghost()
                            .icon(Icon::new(IconName::RefreshCw))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.load_agents(cx))),
                    ),
            )
            .when(list.is_empty(), |column| {
                column.child(value(palette, "No agents found"))
            })
            .children(
                list.iter()
                    .map(|agent| crate::agents::card(agent, palette, cx)),
            )
            .into_any_element()
    }

    fn render_appearance(&self, palette: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let settings = Settings::get(cx);
        let acrylic = settings.acrylic;
        let opacity = settings.opacity;
        let motion = settings.motion;
        let noise = settings.noise;
        let grain = settings.grain;
        let compact = settings.compact;
        let ui_scale = settings.ui_scale();
        let text_scale = settings.text_scale();
        let custom = settings.accent.is_some();

        v_flex()
            .when(!super::MOBILE, |column| {
                column.child(
                    row(
                        palette,
                        "Acrylic window",
                        Some("Show the desktop through the window."),
                    )
                    .child(
                        Switch::new("acrylic")
                            .checked(acrylic)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, checked: &bool, window, cx| {
                                this.change(window, cx, |settings| settings.acrylic = *checked);
                            })),
                    ),
                )
            })
            .when(!super::MOBILE, |column| {
                column.child(
                    row(
                        palette,
                        "Window opacity",
                        Some("Make the window background see-through."),
                    )
                    .child(slider(palette, &self.opacity, opacity)),
                )
            })
            .child(
                row(
                    palette,
                    "Compact mode",
                    Some("Fit more sessions in the sidebar."),
                )
                .child(
                    Switch::new("compact")
                        .checked(compact)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, checked: &bool, window, cx| {
                            this.change(window, cx, |settings| settings.compact = *checked);
                        })),
                ),
            )
            .child(
                row(palette, "UI scale", Some("Size of the whole interface.")).child(slider(
                    palette,
                    &self.ui_scale,
                    ui_scale,
                )),
            )
            .child(
                row(palette, "Text size", Some("Size of conversation text.")).child(slider(
                    palette,
                    &self.text_scale,
                    text_scale,
                )),
            )
            .child(
                row(
                    palette,
                    "Primary color",
                    Some("Color of primary buttons and focus rings."),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .when(custom, |row| {
                            row.child(
                                Button::new("accent-reset")
                                    .small()
                                    .ghost()
                                    .label("Reset")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.accent
                                            .update(cx, |state, cx| state.clear_value(window, cx));
                                        this.change(window, cx, |settings| settings.accent = None);
                                    })),
                            )
                        })
                        .child(
                            ColorPicker::new(&self.accent)
                                .featured_colors(
                                    ACCENTS.iter().map(|hex| rgb(*hex).into()).collect(),
                                )
                                .cursor_pointer(),
                        ),
                ),
            )
            .child(
                row(
                    palette,
                    "Noise",
                    Some("Add a film grain texture to the window."),
                )
                .child(
                    Switch::new("noise")
                        .checked(noise)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, checked: &bool, window, cx| {
                            this.change(window, cx, |settings| settings.noise = *checked);
                        })),
                ),
            )
            .when(noise, |column| {
                column.child(motion::rise(
                    row(palette, "Noise level", None).child(slider(palette, &self.grain, grain)),
                    "grain-row",
                ))
            })
            .child(
                row(
                    palette,
                    "Animations",
                    Some("Animate pages, lists and messages."),
                )
                .child(
                    Switch::new("motion")
                        .checked(motion)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, checked: &bool, window, cx| {
                            this.change(window, cx, |settings| settings.motion = *checked);
                        })),
                ),
            )
            .into_any_element()
    }
}

pub(crate) const ACCENTS: [u32; 10] = [
    0x3b82f6, 0x6366f1, 0x8b5cf6, 0xec4899, 0xef4444, 0xf97316, 0xf59e0b, 0x22c55e, 0x14b8a6,
    0xededed,
];

fn slider(palette: &Palette, state: &Entity<SliderState>, fraction: f32) -> gpui_kit::Div {
    h_flex()
        .flex_none()
        .w(rems(14.))
        .gap_3()
        .child(div().flex_1().cursor_pointer().child(Slider::new(state)))
        .child(
            value(palette, format!("{}%", (fraction * 100.).round()))
                .w(rems(2.75))
                .text_right(),
        )
}

fn label(palette: &Palette, title: &'static str, hint: Option<&'static str>) -> gpui_kit::Div {
    v_flex()
        .gap_0p5()
        .child(div().child(title))
        .children(hint.map(|hint| div().text_sm().text_color(palette.muted).child(hint)))
}

fn row(palette: &Palette, title: &'static str, hint: Option<&'static str>) -> gpui_kit::Div {
    h_flex()
        .justify_between()
        .items_center()
        .gap_6()
        .py_3()
        .child(label(palette, title, hint).flex_1().min_w_0())
}

fn value(palette: &Palette, text: impl Into<SharedString>) -> gpui_kit::Div {
    div()
        .flex_none()
        .text_sm()
        .text_color(palette.muted)
        .child(text.into())
}
