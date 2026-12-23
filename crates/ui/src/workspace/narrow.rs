use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Window, div, px};

use super::{MOBILE, Page, Workspace, privacy, side};
use crate::motion::{self, Phase};
use crate::style::Palette;

impl Workspace {
    pub(super) fn render_narrow(
        &self,
        pages: Vec<Phase<Page>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::of(cx);
        let (veil_sidebar, veil_content) = privacy::veiled(cx);
        let deeper = |page: &Page| !matches!(page, Page::Home);

        motion::axis(pages, deeper, |page| {
            let chat = match page {
                Page::Chat(chat) => Some(chat.entity_id().as_u64()),
                _ => None,
            };
            let (body, veiled) = match page {
                Page::Home => (
                    self.side(side::HOME, palette.panel, window, cx),
                    veil_sidebar,
                ),
                _ => (self.render_page(page, true, window, cx), veil_content),
            };
            let root = div()
                .size_full()
                .relative()
                .bg(palette.panel)
                .child(privacy::veil("veil-page", veiled, body, window, cx));
            let Some(chat) = chat else {
                return root.into_any_element();
            };

            let unread = self.rows(cx).unread.then_some(());
            let dots = motion::presence(("chat-unread", chat), unread, window, cx);
            let dot = motion::slot(dots, |()| {
                div()
                    .size_2()
                    .rounded_full()
                    .bg(palette.unread)
                    .into_any_element()
            });

            root.child(
                div()
                    .absolute()
                    .top(px(13.))
                    .left(px(if MOBILE { 51. } else { 43. }))
                    .child(dot),
            )
            .into_any_element()
        })
        .into_any_element()
    }
}
