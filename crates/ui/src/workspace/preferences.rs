use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::color_picker::ColorPicker;
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::slider::{Slider, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Colorize, Icon, Sizable, Size, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Entity, Hsla, SharedString, Window, div, px, rems, rgb,
    rgba,
};

use super::devices::{Listing, Manage};
use super::{Page, Workspace, header};
use crate::invite::{Invite, Paired};
use crate::settings::Settings;
use crate::style::Palette;
use crate::{Profile, Scanner};
use crate::{menu, motion, smooth};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    General,
    Devices,
    Sync,
    Appearance,
    Voice,
}

pub(super) const SECTIONS: [(Section, IconName, &str); 5] = [
    (Section::General, IconName::Settings, "General"),
    (Section::Devices, IconName::Monitor, "Devices"),
    (Section::Sync, IconName::ArrowLeftRight, "Sync"),
    (Section::Appearance, IconName::Palette, "Appearance"),
    (Section::Voice, IconName::Mic, "Voice"),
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !back {
            return self.render_section_page(section, false, window, cx);
        }

        let page = motion::presence(
            "settings-page",
            Some(self.section_open.then_some(section)),
            window,
            cx,
        );

        motion::stage(page, |page| match page {
            Some(section) => self.render_section_page(*section, true, window, cx),
            None => self.render_settings_list(window, cx),
        })
        .into_any_element()
    }

    fn render_settings_list(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::of(cx);
        let hover = palette.hover;

        v_flex()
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
            .child(
                v_flex()
                    .px_2()
                    .gap_0p5()
                    .children(SECTIONS.iter().map(|&(id, icon, label)| {
                        let row = h_flex()
                            .id(label)
                            .gap_3()
                            .px_3()
                            .h_12()
                            .rounded_lg()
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
                                this.show(Page::Settings(id), cx);
                            }));

                        motion::pressed(
                            SharedString::from(format!("settings-press/{label}")),
                            row,
                            window,
                            cx,
                            move |row, t| row.bg(hover.opacity(t)),
                        )
                    })),
            )
            .into_any_element()
    }

    fn render_section_page(
        &self,
        section: Section,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::of(cx);
        let content = if back {
            self.render_section(section, back, &palette, window, cx)
        } else {
            let shown = motion::presence("settings-section", Some(section), window, cx);
            motion::band(shown, |&section| {
                self.render_section(section, back, &palette, window, cx)
            })
            .into_any_element()
        };
        let body = v_flex()
            .id("settings-body")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .when(back, |body| body.px_4())
            .when(!back, |body| body.px_6())
            .pb_6()
            .child(content);
        let body = smooth::region("settings-scroll", body, window, cx);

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
                                    cx.notify();
                                })),
                        )
                    })
                    .child(div().font_semibold().child(if back {
                        title(section)
                    } else {
                        "Settings"
                    })),
            ))
            .child(h_flex().flex_1().min_h_0().items_start().child(body))
            .into_any_element()
    }

    fn render_section(
        &self,
        section: Section,
        back: bool,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = match section {
            Section::General => self.render_general(palette, cx),
            Section::Devices => self.render_devices(palette, window, cx),
            Section::Sync => self.render_sync(palette, window, cx),
            Section::Appearance => self.render_appearance(palette, window, cx),
            Section::Voice => self.render_voice(palette, window, cx),
        };

        v_flex()
            .w_full()
            .max_w(rems(40.))
            .when(!back, |column| {
                column.child(div().pt_2().pb_1().font_semibold().child(title(section)))
            })
            .child(
                div()
                    .mt_2()
                    .px_4()
                    .rounded_xl()
                    .border_1()
                    .border_color(palette.selected)
                    .bg(palette.hover)
                    .overflow_hidden()
                    .child(div().mt(px(-1.)).child(body)),
            )
            .into_any_element()
    }

    pub(super) fn render_settings_nav(
        &self,
        section: Section,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        v_flex()
            .flex_1()
            .min_h_0()
            .px_2()
            .child(
                div()
                    .px_2()
                    .pt_3()
                    .pb_1()
                    .text_xs()
                    .text_color(palette.muted)
                    .child("Settings"),
            )
            .children(SECTIONS.iter().map(|&(id, icon, label)| {
                self.nav(
                    icon,
                    label,
                    id == section,
                    window,
                    cx,
                    move |this, _, cx| this.show(Page::Settings(id), cx),
                )
            }))
    }

    fn render_general(&self, palette: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let device = self
            .remote
            .as_ref()
            .map(|remote| remote.name.clone())
            .unwrap_or_default();
        let user = cx.global::<Profile>().me.clone();

        v_flex()
            .child(row("Version").child(value(palette, env!("CARGO_PKG_VERSION"))))
            .child(row("Device").child(value(palette, device)))
            .child(row("User").child(value(palette, user)))
            .when(!super::MOBILE, |column| {
                let settings = Settings::get(cx);
                let (auto_update, background) = (settings.auto_update, settings.background);
                column
                    .child(
                        row("Update automatically").child(
                            Switch::new("auto-update")
                                .checked(auto_update)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, checked: &bool, window, cx| {
                                    this.change(window, cx, |settings| {
                                        settings.auto_update = *checked
                                    });
                                })),
                        ),
                    )
                    .child(
                        row("Keep running in background").child(
                            Switch::new("background")
                                .checked(background)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, checked: &bool, window, cx| {
                                    this.change(window, cx, |settings| {
                                        settings.background = *checked
                                    });
                                })),
                        ),
                    )
            })
            .into_any_element()
    }

    fn render_devices(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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

    fn render_sync(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pairing = cx.global::<Profile>().pairing.is_some() && self.remote.is_some();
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
            )
            .into_any_element()
    }

    fn render_appearance(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
        let reset = motion::presence("accent-reset", custom.then_some(()), window, cx);
        let level = motion::presence("grain-row", noise.then_some(()), window, cx);

        v_flex()
            .when(!super::MOBILE, |column| {
                column.child(
                    row("Acrylic window").child(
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
                column.child(row("Window opacity").child(slider(palette, &self.opacity, opacity)))
            })
            .child(
                row("Compact mode").child(
                    Switch::new("compact")
                        .checked(compact)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, checked: &bool, window, cx| {
                            this.change(window, cx, |settings| settings.compact = *checked);
                        })),
                ),
            )
            .child(row("UI scale").child(slider(palette, &self.ui_scale, ui_scale)))
            .child(row("Text size").child(slider(palette, &self.text_scale, text_scale)))
            .child(
                row("Primary color").child(
                    h_flex()
                        .gap_2()
                        .when(!reset.is_empty(), |row| {
                            row.child(motion::slot(reset, |_| {
                                Button::new("accent-reset")
                                    .small()
                                    .ghost()
                                    .label("Reset")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.accent
                                            .update(cx, |state, cx| state.clear_value(window, cx));
                                        this.change(window, cx, |settings| settings.accent = None);
                                    }))
                                    .into_any_element()
                            }))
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
                row("Noise").child(
                    Switch::new("noise")
                        .checked(noise)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, checked: &bool, window, cx| {
                            this.change(window, cx, |settings| settings.noise = *checked);
                        })),
                ),
            )
            .child(motion::band(level, |_| {
                row("Noise level")
                    .child(slider(palette, &self.grain, grain))
                    .into_any_element()
            }))
            .child(
                row("Animations").child(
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

fn title(section: Section) -> &'static str {
    SECTIONS
        .iter()
        .find(|(id, ..)| *id == section)
        .map_or("Settings", |(_, _, label)| *label)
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

fn label(title: &'static str) -> gpui_kit::Div {
    div().child(title)
}

pub(super) fn row(title: &'static str) -> motion::Edge<gpui_kit::Div> {
    motion::edge(h_flex())
        .border_t_1()
        .border_color(rgba(0xffffff0d))
        .justify_between()
        .items_center()
        .gap_6()
        .py_3()
        .child(label(title).flex_1().min_w_0())
}

fn value(palette: &Palette, text: impl Into<SharedString>) -> gpui_kit::Div {
    div()
        .flex_none()
        .text_sm()
        .text_color(palette.muted)
        .child(text.into())
}
