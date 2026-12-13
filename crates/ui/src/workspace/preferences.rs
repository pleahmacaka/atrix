use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::color_picker::ColorPicker;
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::input::Input;
use gpui_kit::component::slider::{Slider, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Colorize, Icon, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Window, div, px, rems, rgb, rgba};

use super::outdated;
use super::{Page, Workspace, header};
use crate::Profile;
use crate::invite::{Invite, Paired};
use crate::settings::Settings;
use crate::style::Palette;
use crate::{menu, motion, smooth};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    General,
    Devices,
    Agents,
    Sync,
    Appearance,
    Voice,
}

pub(super) const SECTIONS: [(Section, IconName, &str); 6] = [
    (Section::General, IconName::Settings, "General"),
    (Section::Devices, IconName::Monitor, "Devices"),
    (Section::Agents, IconName::Bot, "Agents"),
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

    pub(super) fn show_invite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
            let wait = shown
                .iter()
                .filter(|phase| phase.leaving)
                .map(|phase| phase.level)
                .fold(0., f32::max);

            div()
                .relative()
                .w_full()
                .children(shown.iter().map(|phase| {
                    let body = div()
                        .id(SharedString::from(format!(
                            "section/{}",
                            title(phase.value)
                        )))
                        .w_full()
                        .child(self.render_section(phase.value, back, &palette, window, cx));
                    if phase.leaving {
                        body.absolute()
                            .top_0()
                            .left_0()
                            .opacity(phase.level)
                            .child(div().absolute().inset_0().occlude())
                    } else {
                        body.opacity(phase.level * (1. - wait))
                    }
                }))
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
        let filter = self.filter(section, cx);
        let body = match section {
            Section::General => self.render_general(&filter, palette, window, cx),
            Section::Devices => self.render_devices(&filter, palette, window, cx),
            Section::Agents => self.render_agents(&filter, palette, window, cx),
            Section::Sync => self.render_sync(&filter, palette, window, cx),
            Section::Appearance => self.render_appearance(&filter, palette, window, cx),
            Section::Voice => self.render_voice(&filter, palette, window, cx),
        };
        let body = if section == Section::Agents {
            div().mt_2().child(body)
        } else {
            div()
                .mt_2()
                .px_4()
                .rounded_xl()
                .border_1()
                .border_color(palette.selected)
                .bg(palette.hover)
                .overflow_hidden()
                .child(div().mt(px(-1.)).child(body))
        };

        v_flex()
            .w_full()
            .max_w(rems(40.))
            .when(!back, |column| {
                column.child(div().pt_2().pb_1().font_semibold().child(title(section)))
            })
            .child(body)
            .into_any_element()
    }

    fn render_agents(
        &self,
        filter: &Filter,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = if super::MOBILE {
            Vec::new()
        } else {
            self.outdated_rows(cx)
        };
        let view = cx.entity().downgrade();
        let list: Vec<_> = self
            .agents
            .iter()
            .filter(|agent| filter.admits(&crate::agents::name(&agent.harness)))
            .cloned()
            .collect();
        let tools = outdated::tools(&rows, &view, window, cx);
        let side = |agent: &atrix_client::Agent, window: &mut Window, cx: &mut App| {
            outdated::side(&rows, agent, &view, window, cx)
        };
        let cards = crate::agents::cards("settings-agent-cards", &list, palette, &side, window, cx);
        let empty = motion::presence("agents-empty", list.is_empty().then_some(()), window, cx);
        let muted = palette.muted;

        v_flex()
            .gap_2()
            .child(tools)
            .children(cards)
            .child(motion::band(empty, |_| {
                div()
                    .py_2()
                    .text_sm()
                    .text_color(muted)
                    .child("No agents")
                    .into_any_element()
            }))
            .into_any_element()
    }

    fn filter(&self, section: Section, cx: &App) -> Filter {
        let query = self.settings_filter.read(cx).value().trim().to_lowercase();
        let open = query.is_empty() || title(section).to_lowercase().contains(&query);

        Filter((!open).then_some(query))
    }

    fn admits(&self, section: Section, cx: &App) -> bool {
        let filter = self.filter(section, cx);

        filter.0.is_none()
            || self
                .titles(section)
                .iter()
                .any(|title| filter.admits(title))
    }

    pub(super) fn follow_filter(&mut self, cx: &mut Context<Self>) {
        let Page::Settings(section) = self.page else {
            return;
        };
        if self.admits(section, cx) {
            return;
        }

        if let Some(&(id, ..)) = SECTIONS.iter().find(|(id, ..)| self.admits(*id, cx)) {
            self.show(Page::Settings(id), cx);
        }
    }

    pub(super) fn keep(
        &self,
        filter: &Filter,
        title: &str,
        element: impl IntoElement,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let id = SharedString::from(format!("keep/{title}"));
        let shown = motion::presence(id, filter.admits(title).then_some(()), window, cx);
        let mut element = Some(element.into_any_element());

        motion::band(shown, |_| {
            element.take().unwrap_or_else(|| div().into_any_element())
        })
        .into_any_element()
    }

    fn titles(&self, section: Section) -> Vec<String> {
        let fixed: &[&str] = match section {
            Section::General => &[
                "Version",
                "Device",
                "User",
                "Update automatically",
                "Keep running in background",
            ],
            Section::Sync => &["Pair a device", "Add device"],
            Section::Appearance => &[
                "Acrylic window",
                "Window opacity",
                "Compact mode",
                "UI scale",
                "Text size",
                "Primary color",
                "Noise",
                "Noise level",
                "Animations",
            ],
            Section::Devices | Section::Agents | Section::Voice => &[],
        };
        let dynamic: Vec<String> = match section {
            Section::Devices => (self.devices.iter())
                .map(|device| device.remote.name.clone())
                .collect(),
            Section::Agents => (self.agents.iter())
                .map(|agent| crate::agents::name(&agent.harness))
                .collect(),
            Section::Voice => super::voice::names(),
            _ => Vec::new(),
        };

        fixed
            .iter()
            .map(|title| (*title).to_owned())
            .chain(dynamic)
            .collect()
    }

    pub(super) fn render_settings_nav(
        &self,
        section: Section,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let sections = SECTIONS
            .iter()
            .filter(|(id, ..)| self.admits(*id, cx))
            .map(|&(id, icon, label)| (label, (id, icon, label)))
            .collect();
        let shown = motion::presence_list("settings-nav", sections, window, cx);
        let rows: Vec<AnyElement> = shown
            .iter()
            .map(|phase| {
                let (id, icon, label) = phase.value;
                let nav = self.nav(
                    icon,
                    label,
                    id == section,
                    window,
                    cx,
                    move |this, _, cx| this.show(Page::Settings(id), cx),
                );
                motion::row(phase, nav)
            })
            .collect();
        let field = menu::editable(&self.settings_filter).child(
            Input::new(&self.settings_filter)
                .small()
                .prefix(
                    Icon::new(IconName::Search)
                        .size_3p5()
                        .text_color(palette.muted),
                )
                .cleanable(true),
        );

        v_flex()
            .flex_1()
            .min_h_0()
            .px_2()
            .child(div().px_1().pt_3().pb_1().child(field))
            .children(rows)
    }

    fn render_general(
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

        v_flex()
            .child(self.keep(
                filter,
                "Version",
                row("Version").child(value(palette, env!("CARGO_PKG_VERSION"))),
                window,
                cx,
            ))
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
            ))
            .when(!super::MOBILE, |column| {
                let settings = Settings::get(cx);
                let (auto_update, background) = (settings.auto_update, settings.background);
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
                column
                    .child(self.keep(filter, "Update automatically", update, window, cx))
                    .child(self.keep(
                        filter,
                        "Keep running in background",
                        keep_running,
                        window,
                        cx,
                    ))
            })
            .into_any_element()
    }

    fn render_appearance(
        &self,
        filter: &Filter,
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
        let level = motion::presence(
            "grain-row",
            (noise && filter.admits("Noise level")).then_some(()),
            window,
            cx,
        );
        let toggle = |id: &'static str, on: bool, edit: fn(&mut Settings, bool)| {
            Switch::new(id)
                .checked(on)
                .cursor_pointer()
                .on_click(cx.listener(move |this, checked: &bool, window, cx| {
                    let checked = *checked;
                    this.change(window, cx, |settings| edit(settings, checked));
                }))
        };
        let acrylic =
            row("Acrylic window").child(toggle("acrylic", acrylic, |s, on| s.acrylic = on));
        let compact = row("Compact mode").child(toggle("compact", compact, |s, on| s.compact = on));
        let noise = row("Noise").child(toggle("noise", noise, |s, on| s.noise = on));
        let animations = row("Animations").child(toggle("motion", motion, |s, on| s.motion = on));
        let accent = row("Primary color").child(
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
                        .featured_colors(ACCENTS.iter().map(|hex| rgb(*hex).into()).collect())
                        .cursor_pointer(),
                ),
        );
        let opacity = row("Window opacity").child(slider(palette, &self.opacity, opacity));
        let ui_scale = row("UI scale").child(slider(palette, &self.ui_scale, ui_scale));
        let text_scale = row("Text size").child(slider(palette, &self.text_scale, text_scale));

        v_flex()
            .when(!super::MOBILE, |column| {
                column
                    .child(self.keep(filter, "Acrylic window", acrylic, window, cx))
                    .child(self.keep(filter, "Window opacity", opacity, window, cx))
            })
            .child(self.keep(filter, "Compact mode", compact, window, cx))
            .child(self.keep(filter, "UI scale", ui_scale, window, cx))
            .child(self.keep(filter, "Text size", text_scale, window, cx))
            .child(self.keep(filter, "Primary color", accent, window, cx))
            .child(self.keep(filter, "Noise", noise, window, cx))
            .child(motion::band(level, |_| {
                row("Noise level")
                    .child(slider(palette, &self.grain, grain))
                    .into_any_element()
            }))
            .child(self.keep(filter, "Animations", animations, window, cx))
            .into_any_element()
    }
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

pub(super) fn slider(
    palette: &Palette,
    state: &Entity<SliderState>,
    fraction: f32,
) -> gpui_kit::Div {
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

pub(super) fn label(title: &'static str) -> gpui_kit::Div {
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

pub(super) fn value(palette: &Palette, text: impl Into<SharedString>) -> gpui_kit::Div {
    div()
        .flex_none()
        .text_sm()
        .text_color(palette.muted)
        .child(text.into())
}

pub(super) struct Filter(Option<String>);

impl Filter {
    pub(super) fn admits(&self, text: &str) -> bool {
        self.0
            .as_ref()
            .is_none_or(|query| text.to_lowercase().contains(query))
    }
}
