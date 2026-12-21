use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnimationExt, AnyElement, App, ClickEvent, Context, Div, Hsla, SharedString,
    SpringAnimationElement, Stateful, Window, div, px,
};

use super::sessions::Cells;
use super::{MOBILE, Page, Section, Workspace};
use crate::menu::Dropdown;
use crate::style::Palette;
use crate::touch::Touch;
use crate::{chrome, motion};

const PEEK_GRACE: Duration = Duration::from_millis(300);

impl Workspace {
    pub(super) fn render_sidebar(
        &self,
        full: bool,
        headed: bool,
        surface: Hsla,
        cells: &Cells,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::of(cx);
        let return_page = window.use_keyed_state("settings-return-page", cx, |_, _| Page::Home);
        if !matches!(self.page, Page::Settings(_)) {
            return_page.update(cx, |page, _| *page = self.page.clone());
        }

        if full {
            return self.render_home(surface, &palette, cells, window, cx);
        }

        let content_surface = palette.panel;
        let mode = match self.page {
            Page::Search => Mode::Search,
            Page::Knowledge(_) => Mode::Knowledge,
            _ if self.chatting(cx) => Mode::Chat,
            _ => Mode::Sessions,
        };
        let modes = motion::presence_by(
            "sidebar-mode",
            Some((std::mem::discriminant(&mode), mode)),
            window,
            cx,
        );
        let listed = modes
            .iter()
            .any(|phase| matches!(phase.value, Mode::Sessions));
        let mut sessions = listed.then(|| {
            let pinned = self.render_pinned(content_surface, cells, window, cx);
            v_flex()
                .size_full()
                .children(pinned.map(|pinned| pinned.pt_2()))
                .child(self.sessions_header(&palette, window, cx))
                .child(self.render_list(false, content_surface, cells, window, cx))
                .into_any_element()
        });
        let middle = motion::stage(modes, |mode| match mode {
            Mode::Search => self.render_facets(&palette, window, cx).into_any_element(),
            Mode::Knowledge => match self.knowledge.clone() {
                Some(knowledge) => {
                    knowledge.update(cx, |knowledge, cx| knowledge.render_nav(window, cx))
                }
                None => div().into_any_element(),
            },
            Mode::Chat => self.render_channels(window, cx).into_any_element(),
            Mode::Sessions => sessions.take().unwrap_or_else(|| div().into_any_element()),
        });
        let new = self.quiet_nav(
            IconName::Plus,
            "New session",
            matches!(self.page, Page::New(_) | Page::Home),
            window,
            cx,
            |this, window, cx| this.new_session(window, cx),
        );
        let search = self.quiet_nav(
            IconName::Search,
            "Search",
            matches!(self.page, Page::Search),
            window,
            cx,
            |this, window, cx| this.open_finder(window, cx),
        );

        let switching = self.chat_enabled(cx) && !headed;
        let switch = motion::presence("mode-switch", switching.then_some(()), window, cx);
        let switch = motion::band(switch, |_| {
            self.render_quiet_switch(window, cx).into_any_element()
        });
        let navs = motion::presence(
            "sessions-nav",
            (!matches!(mode, Mode::Chat)).then_some(()),
            window,
            cx,
        );
        let knowledge = motion::presence(
            "knowledge-nav",
            crate::Settings::get(cx).knowledge.then_some(()),
            window,
            cx,
        );
        let knowledge = motion::band(knowledge, |_| {
            self.quiet_nav(
                IconName::Library,
                "Knowledge",
                matches!(self.page, Page::Knowledge(_)),
                window,
                cx,
                |this, _, cx| this.open_knowledge(cx),
            )
            .into_any_element()
        });
        let mut navs_content = Some(
            v_flex()
                .px_2()
                .gap_0p5()
                .child(new)
                .child(search)
                .child(knowledge)
                .children(MOBILE.then(|| self.inbox_nav(window, cx)))
                .into_any_element(),
        );
        let navs = motion::band(navs, |_| {
            navs_content
                .take()
                .unwrap_or_else(|| div().into_any_element())
        });

        let main = v_flex()
            .size_full()
            .when(!headed, |main| main.pt_1())
            .child(switch)
            .child(navs)
            .child(div().flex_1().min_h_0().child(middle))
            .into_any_element();
        let view = match self.page {
            Page::Settings(section) if self.sidebar => SidebarView::Settings(section),
            _ => SidebarView::Main,
        };
        let key = std::mem::discriminant(&view);
        let views = motion::presence_by("sidebar-view", Some((key, view)), window, cx);
        let mut main = Some(main);
        let back_to = return_page.read(cx).clone();
        let content = motion::stage(views, |view| match view {
            SidebarView::Main => main.take().unwrap_or_else(|| div().into_any_element()),
            SidebarView::Settings(section) => {
                let target = back_to.clone();
                let back = h_flex().flex_none().h_12().px_2().items_center().child(
                    Button::new("settings-back")
                        .ghost()
                        .small()
                        .touch()
                        .icon(Icon::new(IconName::ArrowLeft))
                        .label("Back")
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.section_open = false;
                            this.show(target.clone(), cx);
                        })),
                );

                v_flex()
                    .size_full()
                    .when(!headed, |view| view.child(back))
                    .child(self.render_settings_nav(*section, &palette, window, cx))
                    .into_any_element()
            }
        });
        let top = headed.then(|| self.render_sidebar_top(back_to, window, cx));

        v_flex()
            .h_full()
            .w(px(self.sidebar_width))
            .flex_none()
            .px_1p5()
            .pb_1p5()
            .when(headed, |column| column.pt_1p5())
            .child(
                v_flex()
                    .size_full()
                    .min_h_0()
                    .rounded_2xl()
                    .bg(content_surface)
                    .overflow_hidden()
                    .children(top)
                    .child(div().flex_1().min_h_0().child(content))
                    .child(self.render_footer(window, cx)),
            )
            .into_any_element()
    }

    fn render_sidebar_top(
        &self,
        back_to: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let top = match self.page {
            Page::Settings(_) if self.sidebar => Some(Top::Back),
            _ if self.chat_enabled(cx) => Some(Top::Switch),
            _ => None,
        };
        let tops = motion::presence("sidebar-top", top, window, cx);
        let content = motion::blend(tops, |top| match top {
            Top::Back => h_flex()
                .child(
                    Button::new("settings-back")
                        .ghost()
                        .small()
                        .occlude()
                        .icon(Icon::new(IconName::ArrowLeft))
                        .label("Back")
                        .cursor_pointer()
                        .on_click(cx.listener({
                            let target = back_to.clone();
                            move |this, _, _, cx| {
                                this.section_open = false;
                                this.show(target.clone(), cx);
                            }
                        })),
                )
                .into_any_element(),
            Top::Switch => self
                .render_quiet_switch(window, cx)
                .occlude()
                .mx_0()
                .mb_0()
                .into_any_element(),
        });

        chrome::drag(
            h_flex()
                .flex_none()
                .h(px(chrome::ROW))
                .pl(px(34.))
                .pr_2()
                .items_center(),
        )
        .child(content.flex_1())
        .into_any_element()
    }

    fn render_home(
        &self,
        surface: Hsla,
        palette: &Palette,
        cells: &Cells,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let switch = motion::presence(
            "home-mode-switch",
            self.chat_enabled(cx).then_some(()),
            window,
            cx,
        );
        let switch = motion::band(switch, |_| {
            self.render_mode_switch(window, cx)
                .mx_4()
                .mb_2()
                .into_any_element()
        });
        let modes = motion::presence("home-mode", Some(self.chatting(cx)), window, cx);
        let body = motion::stage(modes, |chatting| {
            if *chatting {
                return self.render_channels(window, cx).px_2().into_any_element();
            }
            let pinned = self.render_pinned(surface, cells, window, cx);

            v_flex()
                .size_full()
                .relative()
                .children(pinned.map(|pinned| pinned.pt_2()))
                .child(self.render_home_search(palette, cx))
                .child(self.render_list(true, surface, cells, window, cx))
                .child(self.render_home_new(cx))
                .into_any_element()
        });

        v_flex()
            .size_full()
            .child(self.render_home_header(window, cx))
            .children(
                self.render_upgrade(window, cx)
                    .map(|banner| div().px_4().child(banner)),
            )
            .child(switch)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn render_home_header(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let knowledge = motion::presence(
            "knowledge-open",
            crate::Settings::get(cx).knowledge.then_some(()),
            window,
            cx,
        );
        let knowledge = motion::slot(knowledge, |_| {
            Button::new("knowledge")
                .ghost()
                .touch()
                .icon(Icon::new(IconName::Library))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.open_knowledge(cx)))
                .into_any_element()
        });
        let refresh = Button::new("refresh")
            .ghost()
            .touch()
            .icon(Icon::new(IconName::RefreshCw))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
        let settings = Button::new("settings")
            .ghost()
            .touch()
            .icon(Icon::new(IconName::Settings))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.section_open = false;
                this.show(Page::Settings(Section::General), cx);
            }));
        let chatting = self.chatting(cx);
        let filter = motion::presence("home-filter", (!chatting).then_some(()), window, cx);
        let filter = motion::slot(filter, |_| {
            self.filter_menu("filter", false, cx).into_any_element()
        });
        let actions = h_flex()
            .gap_1()
            .when(MOBILE, |row| {
                row.child(self.render_inbox_button(window, cx))
            })
            .child(knowledge)
            .child(filter)
            .child(refresh)
            .child(settings);
        let title = if chatting { "Bot" } else { "Sessions" };
        let titles = motion::presence("home-title", Some(title), window, cx);
        let title = motion::slot(titles, |title| {
            div()
                .text_xl()
                .font_semibold()
                .child(*title)
                .into_any_element()
        });

        h_flex()
            .flex_none()
            .h_16()
            .pl_4()
            .pr_2()
            .items_center()
            .justify_between()
            .child(title)
            .child(actions)
    }

    fn render_home_search(&self, palette: &Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        h_flex()
            .id("search")
            .flex_none()
            .mx_4()
            .mb_2()
            .h_10()
            .px_3()
            .gap_2()
            .rounded_xl()
            .border_1()
            .border_color(palette.border)
            .bg(palette.raised)
            .text_color(palette.muted)
            .child(Icon::new(IconName::Search).size_4())
            .child("Search sessions")
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx)))
    }

    fn render_home_new(&self, cx: &mut Context<Self>) -> Div {
        div().absolute().bottom_4().right_4().child(
            Button::new("new")
                .primary()
                .large()
                .h_12()
                .px_5()
                .rounded_full()
                .shadow_lg()
                .icon(Icon::new(IconName::SquarePen))
                .label("New session")
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| this.new_session(window, cx))),
        )
    }

    pub(super) fn nav(
        &self,
        icon: IconName,
        label: &'static str,
        active: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> SpringAnimationElement<Stateful<Div>> {
        let muted = Palette::of(cx).muted;
        let click = cx.listener(move |this, _, window, cx| click(this, window, cx));

        nav_item(
            label,
            Icon::new(icon).size_4().text_color(muted),
            label,
            active,
            window,
            cx,
            click,
        )
    }

    fn quiet_nav(
        &self,
        icon: IconName,
        label: &'static str,
        active: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> SpringAnimationElement<Stateful<Div>> {
        let palette = Palette::of(cx);
        let click = cx.listener(move |this, _, window, cx| click(this, window, cx));
        let row = h_flex()
            .id(label)
            .relative()
            .gap_2p5()
            .px_3()
            .h_9()
            .when(MOBILE, |row| row.h_12().gap_3().text_base())
            .rounded_lg()
            .text_sm()
            .text_color(palette.text)
            .child(motion::highlight(
                SharedString::from(format!("quiet-active/{label}")),
                active,
                palette.selected,
            ))
            .child(Icon::new(icon).size_4().text_color(palette.muted))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .cursor_pointer()
            .on_click(click);
        let hover = palette.hover;

        motion::hovered(
            SharedString::from(format!("quiet-hover/{label}")),
            row,
            window,
            cx,
            move |row, t| row.bg(hover.opacity(t)),
        )
    }

    fn render_quiet_switch(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::of(cx);
        let chatting = self.chatting(cx);
        let hover = palette.hover;
        let option =
            |label: &'static str, chat: bool, window: &mut Window, cx: &mut Context<Self>| {
                let active = chatting == chat;
                let tab = h_flex()
                    .id(label)
                    .flex_1()
                    .h_7()
                    .relative()
                    .items_center()
                    .justify_center()
                    .rounded_lg()
                    .text_xs()
                    .when(MOBILE, |tab| tab.h_10().text_base())
                    .text_color(if active { palette.text } else { palette.muted })
                    .child(motion::highlight(
                        SharedString::from(format!("quiet-mode/{label}")),
                        active,
                        palette.selected,
                    ))
                    .child(div().relative().child(label))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.switch_mode(chat, window, cx);
                    }));

                motion::hovered(
                    SharedString::from(format!("quiet-mode-hover/{label}")),
                    tab,
                    window,
                    cx,
                    move |tab, t| tab.bg(hover.opacity(t)),
                )
            };

        h_flex()
            .mx_2()
            .mb_1()
            .p_0p5()
            .gap_0p5()
            .rounded_lg()
            .child(option("Sessions", false, window, cx))
            .child(option("Bot", true, window, cx))
    }

    fn render_footer(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let accent = cx.theme().primary;
        let name = self
            .devices
            .first()
            .map(|device| device.remote.name.clone())
            .unwrap_or_default();
        let initial = name
            .chars()
            .find(|c| c.is_alphanumeric())
            .map_or('?', |c| c.to_ascii_uppercase())
            .to_string();
        let settings = matches!(self.page, Page::Settings(_));
        let (hovered, track) = motion::hovering("device-hover", window, cx);
        let agents = self.agents.clone();
        let profile = h_flex()
            .w_full()
            .gap_2p5()
            .child(
                div()
                    .flex_none()
                    .size_6()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(accent.opacity(0.85))
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().primary_foreground)
                    .child(SharedString::from(initial)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .child(SharedString::from(name)),
            )
            .when(cfg!(debug_assertions), |row| {
                row.child(crate::agents::plan("dev", &palette, cx))
            });
        let device = Button::new("device")
            .custom(ButtonCustomVariant::new(cx).foreground(palette.text))
            .relative()
            .w_full()
            .min_w_0()
            .h_9()
            .px_2()
            .rounded_lg()
            .cursor_pointer()
            .on_hover(track)
            .child(motion::highlight("device-hover", hovered, palette.hover))
            .child(profile)
            .dropdown(Anchor::BottomLeft, move |menu, _, cx| {
                super::profile::build(menu, agents.clone(), cx)
            });
        let (gear_hovered, gear_track) = motion::hovering("settings-hover", window, cx);
        let gear = h_flex()
            .id("open-settings")
            .relative()
            .flex_none()
            .size_9()
            .justify_center()
            .rounded_lg()
            .text_color(palette.muted)
            .cursor_pointer()
            .on_hover(gear_track)
            .child(motion::highlight("selection", settings, palette.selected))
            .child(motion::highlight(
                "settings-hover",
                gear_hovered,
                palette.hover,
            ))
            .child(Icon::new(IconName::Settings).size_4())
            .on_click(cx.listener(|this, _, _, cx| {
                this.section_open = false;
                this.show(Page::Settings(Section::General), cx);
            }));

        v_flex()
            .flex_none()
            .px_2()
            .pb_2()
            .pt_1()
            .gap_2()
            .children(self.render_upgrade(window, cx))
            .child(
                h_flex()
                    .w_full()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(device))
                    .child(gear),
            )
    }

    fn open_knowledge(&mut self, cx: &mut Context<Self>) {
        let knowledge = match self.knowledge.clone() {
            Some(knowledge) => knowledge,
            None => {
                let knowledge = cx.new(crate::knowledge::Knowledge::new);
                self._subscriptions.push(
                    cx.subscribe(&knowledge, |this, _, _: &crate::knowledge::Leave, cx| {
                        this.show(Page::Home, cx)
                    }),
                );
                self._subscriptions
                    .push(cx.observe(&knowledge, |_, _, cx| cx.notify()));
                self.knowledge = Some(knowledge.clone());
                knowledge
            }
        };
        let device = self
            .devices
            .first()
            .map(|device| device.remote.name.clone())
            .unwrap_or_default();
        let remote = self.remote.clone();
        knowledge.update(cx, |knowledge, _| {
            knowledge.set_device(device);
            knowledge.set_remote(remote);
        });
        self.show(Page::Knowledge(knowledge), cx);
    }

    pub(super) fn hover_toggle(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.sidebar {
            return;
        }
        if hovered {
            self.peek = true;
            cx.notify();
            return;
        }

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PEEK_GRACE).await;
            let _ = this.update(cx, |this, cx| {
                if !this.peek_inside {
                    this.peek = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[derive(Clone, Copy)]
enum Mode {
    Sessions,
    Chat,
    Search,
    Knowledge,
}

#[derive(Clone, Copy, PartialEq)]
enum Top {
    Back,
    Switch,
}

#[derive(Clone, Copy)]
enum SidebarView {
    Main,
    Settings(Section),
}

pub(super) fn round_button(
    key: &'static str,
    icon: IconName,
    active: bool,
    small: bool,
    window: &mut Window,
    cx: &mut Context<Workspace>,
    click: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) -> SpringAnimationElement<Stateful<Div>> {
    let palette = Palette::of(cx);
    let click = cx.listener(move |this, _, window, cx| click(this, window, cx));
    let glyph = if small {
        Icon::new(icon).size_3p5()
    } else {
        Icon::new(icon).size_4()
    };
    let row = h_flex()
        .id(key)
        .relative()
        .flex_none()
        .items_center()
        .justify_center()
        .when(small, |row| row.size_6())
        .when(!small, |row| {
            row.when(MOBILE, |row| row.size_12())
                .when(!MOBILE, |row| row.size_8())
        })
        .rounded_full()
        .text_color(palette.muted)
        .cursor_pointer()
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded_full()
                .bg(palette.selected)
                .with_spring(
                    SharedString::from(format!("round-active/{key}")),
                    motion::spring(active),
                    |layer, phase| layer.opacity(phase.0.clamp(0., 1.)),
                ),
        )
        .child(glyph)
        .on_click(click);
    let hover = palette.hover;
    let muted = palette.muted;
    let text = palette.text;

    motion::hovered(
        SharedString::from(format!("round-hover/{key}")),
        row,
        window,
        cx,
        move |row, t| {
            row.bg(hover.opacity(t))
                .text_color(motion::mix(muted, text, t))
        },
    )
}

pub(super) fn nav_item(
    key: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    active: bool,
    window: &mut Window,
    cx: &mut App,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> SpringAnimationElement<Stateful<Div>> {
    let label = div().flex_1().min_w_0().truncate().child(label.into());

    nav_entry(key, icon, label, active, window, cx, click)
}

pub(super) fn nav_entry(
    key: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl IntoElement,
    active: bool,
    window: &mut Window,
    cx: &mut App,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> SpringAnimationElement<Stateful<Div>> {
    let palette = Palette::of(cx);
    let key = key.into();
    let row = h_flex()
        .id(key.clone())
        .gap_2p5()
        .px_2()
        .h_8()
        .relative()
        .rounded_lg()
        .text_sm()
        .when(MOBILE, |row| row.h_12().gap_3().text_base())
        .text_color(palette.text)
        .child(motion::highlight("selection", active, palette.selected))
        .child(icon)
        .child(label)
        .cursor_pointer()
        .on_click(click);

    motion::hovered(
        SharedString::from(format!("nav/{key}")),
        row,
        window,
        cx,
        move |row, t| row.bg(palette.hover.opacity(t)),
    )
}
