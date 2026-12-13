use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, Hsla, SharedString, SpringAnimationElement, Stateful, Window, div, px,
};

use super::{MOBILE, Page, Section, Workspace};
use crate::motion;
use crate::style::Palette;

const PEEK_GRACE: Duration = Duration::from_millis(300);

impl Workspace {
    pub(super) fn render_sidebar(
        &self,
        full: bool,
        surface: Hsla,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::of(cx);

        if full {
            let pinned = self.render_pinned(surface, window, cx);
            let list = self.render_list(true, surface, window, cx);

            return v_flex()
                .size_full()
                .relative()
                .child(
                    h_flex()
                        .flex_none()
                        .h_16()
                        .pl_4()
                        .pr_2()
                        .items_center()
                        .justify_between()
                        .child(div().text_xl().font_semibold().child("Sessions"))
                        .child(
                            h_flex()
                                .gap_1()
                                .child(self.filter_menu("filter", false, cx))
                                .child(
                                    Button::new("refresh")
                                        .ghost()
                                        .icon(Icon::new(IconName::RefreshCw))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                                )
                                .child(
                                    Button::new("settings")
                                        .ghost()
                                        .icon(Icon::new(IconName::Settings))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.section_open = false;
                                            this.show(Page::Settings(Section::General), cx);
                                        })),
                                ),
                        ),
                )
                .children(pinned.map(|pinned| pinned.pt_2()))
                .child(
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
                        .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx))),
                )
                .child(list)
                .child(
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
                            .on_click(
                                cx.listener(|this, _, window, cx| this.new_session(window, cx)),
                            ),
                    ),
                )
                .into_any_element();
        }

        let shortcut = |keys: &'static str| {
            div()
                .flex_none()
                .when(MOBILE, |key| key.hidden())
                .text_xs()
                .text_color(palette.muted)
                .child(keys)
        };
        let settings = match self.page {
            Page::Settings(section) => Some(section),
            _ => None,
        };
        let modes = motion::presence_by(
            "sidebar-mode",
            Some((settings.is_some(), settings)),
            window,
            cx,
        );
        let mut sessions = modes.iter().any(|phase| phase.value.is_none()).then(|| {
            let pinned = self.render_pinned(surface, window, cx);
            v_flex()
                .size_full()
                .children(pinned.map(|pinned| pinned.pt_3()))
                .child(self.sessions_header(&palette, cx))
                .child(self.render_list(false, surface, window, cx))
                .into_any_element()
        });
        let middle = motion::stage(modes, |section| match section {
            Some(section) => self
                .render_settings_nav(*section, &palette, window, cx)
                .into_any_element(),
            None => sessions.take().unwrap_or_else(|| div().into_any_element()),
        });
        let new = self
            .nav(
                IconName::SquarePen,
                "New session",
                matches!(self.page, Page::New(_) | Page::Home),
                window,
                cx,
                |this, window, cx| this.new_session(window, cx),
            )
            .child(shortcut("Ctrl N"));
        let search = self
            .nav(
                IconName::Search,
                "Search",
                matches!(self.page, Page::Search),
                window,
                cx,
                |this, window, cx| this.open_finder(window, cx),
            )
            .child(shortcut("Ctrl Shift F"));

        v_flex()
            .h_full()
            .w(px(self.sidebar_width))
            .flex_none()
            .child(v_flex().px_2().child(new).child(search))
            .child(div().flex_1().min_h_0().child(middle))
            .child(self.render_footer(window, cx))
            .into_any_element()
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
        let palette = Palette::of(cx);
        let row = h_flex()
            .id(label)
            .gap_2p5()
            .px_2()
            .h_8()
            .relative()
            .rounded_lg()
            .text_sm()
            .text_color(palette.text)
            .child(motion::highlight("selection", active, palette.selected))
            .child(Icon::new(icon).size_4().text_color(palette.muted))
            .child(div().flex_1().child(label))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| click(this, window, cx)));

        motion::hovered(
            SharedString::from(format!("nav/{label}")),
            row,
            window,
            cx,
            move |row, t| row.bg(palette.hover.opacity(t)),
        )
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
        let device = h_flex()
            .id("device")
            .gap_2p5()
            .px_2()
            .h_9()
            .relative()
            .rounded_lg()
            .child(motion::highlight("selection", settings, palette.selected))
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
            })
            .child(
                Icon::new(IconName::Settings)
                    .size_4()
                    .text_color(palette.muted),
            )
            .cursor_pointer()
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
            .child(motion::hovered(
                "device-hover",
                device,
                window,
                cx,
                move |row, t| row.bg(palette.hover.opacity(t)),
            ))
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
