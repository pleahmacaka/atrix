use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, Bounds, Context, SharedString, Window, canvas, div, point, px, size,
};

use super::Knowledge;
use super::blocks;
use super::page::Page;
use crate::menu::Dropdown;
use crate::{motion, smooth};

const MARGIN: f32 = 24.;

fn headings(page: &Page) -> Vec<(u64, usize, String)> {
    page.body
        .blocks
        .iter()
        .filter_map(|block| {
            let level = blocks::heading(&block.text)?;
            let text = block.text[level..].trim();
            (!text.is_empty()).then(|| (block.id, level, text.to_owned()))
        })
        .collect()
}

impl Knowledge {
    fn jump(&mut self, id: u64, cx: &mut Context<Self>) {
        self.commit(cx);
        if let Some(page) = self.page.as_ref() {
            page.jump.set(Some(id));
        }
        cx.notify();
    }

    pub(super) fn render_toc(
        &self,
        page: &Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let found = headings(page);
        let shown = motion::presence(
            SharedString::from(format!("kg-toc/{}", page.key)),
            (!found.is_empty()).then_some(()),
            window,
            cx,
        );
        let top = found.iter().map(|(_, level, _)| *level).min().unwrap_or(1);
        let view = cx.entity().downgrade();

        motion::slot(shown, |_| {
            let found = found.clone();
            let view = view.clone();
            Button::new("kg-toc")
                .ghost()
                .small()
                .icon(Icon::new(IconName::TableOfContents))
                .cursor_pointer()
                .dropdown(Anchor::TopRight, move |mut menu, _, _| {
                    for (id, level, text) in &found {
                        let (id, view) = (*id, view.clone());
                        let indent = px(12. * (level - top).min(3) as f32);
                        let text = SharedString::from(text.clone());
                        menu = menu.item(
                            PopupMenuItem::element(move |_, _| {
                                h_flex()
                                    .pl(indent)
                                    .max_w(px(280.))
                                    .child(div().truncate().child(text.clone()))
                            })
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |this, cx| this.jump(id, cx));
                            }),
                        );
                    }
                    menu
                })
                .into_any_element()
        })
        .into_any_element()
    }
}

pub(super) fn anchor(page: &Page, id: u64, scroll: smooth::Smooth) -> impl IntoElement {
    let jump = page.jump.clone();
    let view = page.view.clone();

    canvas(
        move |bounds, window, _| {
            if jump.get() != Some(id) {
                return;
            }
            jump.set(None);
            if let Some(view) = view.get() {
                let top = point(bounds.origin.x, bounds.origin.y - px(MARGIN));
                scroll.reveal_bounds(
                    Bounds::new(top, size(bounds.size.width, view.size.height)),
                    px(0.),
                );
                window.request_animation_frame();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

pub(super) fn viewport(page: &Page) -> impl IntoElement {
    let view = page.view.clone();

    canvas(move |bounds, _, _| view.set(Some(bounds)), |_, _, _, _| {})
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}
