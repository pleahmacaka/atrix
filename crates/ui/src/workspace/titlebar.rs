use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{
    ActiveTheme, Icon, Sizable, StyledExt, ThemeStyled, TitleBar, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Window, div, px};

use super::{Page, WIDE, Workspace, header, outdated, sidebar};
use crate::inbox::{self, Inbox};
use crate::pop::{self, Pop};
use crate::style::Palette;
use crate::touch::Touch;
use crate::{motion, smooth};

impl Workspace {
    pub(super) fn render_title_bar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let wide = window.viewport_size().width >= px(WIDE);
        let toggle = motion::presence("sidebar-toggle", wide.then_some(()), window, cx);
        let searching = matches!(self.page, Page::Search);
        let toggle = motion::slot(toggle, |_| {
            div()
                .occlude()
                .child(
                    Button::new("toggle-sidebar")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::PanelLeft))
                        .cursor_pointer()
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            this.hover_toggle(*hovered, cx);
                        }))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
                )
                .into_any_element()
        });
        let search = motion::presence(
            "title-search",
            (wide && self.sidebar).then_some(()),
            window,
            cx,
        );
        let search = motion::slot(search, |_| {
            div()
                .occlude()
                .child(
                    Button::new("title-search")
                        .ghost()
                        .small()
                        .selected(searching)
                        .icon(Icon::new(IconName::Search))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.open_finder(window, cx))),
                )
                .into_any_element()
        });

        TitleBar::new()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pl_1()
                    .gap_1()
                    .child(toggle)
                    .child(search)
                    .child(self.render_tabs(window, cx)),
            )
            .child(self.render_inbox(window, cx))
    }

    fn render_inbox(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::of(cx);
        let dot = outdated::dot(Inbox::unread(cx), &palette, window, cx);

        h_flex()
            .pr_2()
            .child(
                div().occlude().child(Pop::new(
                    "inbox",
                    Button::new("inbox-trigger")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::Inbox))
                        .cursor_pointer()
                        .child(dot),
                    pop::below,
                    move |_, window, cx| render_list(window, cx),
                )),
            )
            .into_any_element()
    }

    pub(super) fn render_inbox_button(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::of(cx);

        div()
            .relative()
            .child(
                Button::new("inbox-open")
                    .ghost()
                    .touch()
                    .icon(Icon::new(IconName::Inbox))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.show(Page::Inbox, cx))),
            )
            .child(div().absolute().top_0().right_0().child(outdated::dot(
                Inbox::unread(cx),
                &palette,
                window,
                cx,
            )))
            .into_any_element()
    }

    pub(super) fn inbox_nav(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::of(cx);
        let icon = div()
            .relative()
            .p_1()
            .m(px(-4.))
            .child(
                Icon::new(IconName::Inbox)
                    .size_4()
                    .text_color(palette.muted),
            )
            .child(outdated::dot(Inbox::unread(cx), &palette, window, cx));

        let open = cx.listener(|this, _, _, cx| this.show(Page::Inbox, cx));

        sidebar::nav_item(
            "Inbox",
            icon,
            "Inbox",
            matches!(self.page, Page::Inbox),
            window,
            cx,
            open,
        )
        .into_any_element()
    }

    pub(super) fn render_inbox_page(
        &self,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = inbox::list("inbox-page", window, cx)
            .id("inbox-page-list")
            .flex_1()
            .min_h_0()
            .px_3()
            .pb_3()
            .overflow_y_scroll();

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
                                .touch()
                                .icon(Icon::new(IconName::ArrowLeft))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.show(Page::Home, cx))),
                        )
                    })
                    .child(div().font_semibold().child("Inbox")),
            ))
            .child(smooth::region("inbox-page-scroll", body, window, cx))
            .into_any_element()
    }
}

fn render_list(window: &mut Window, cx: &mut App) -> AnyElement {
    let surface = cx.theme().popover;
    let body = inbox::list("inbox", window, cx)
        .id("inbox-list")
        .w(px(320.))
        .max_h(px(420.))
        .overflow_y_scroll();

    v_flex()
        .p_1()
        .popover_style(cx)
        .child(smooth::region("inbox-scroll", body, window, cx).surface(surface))
        .into_any_element()
}
