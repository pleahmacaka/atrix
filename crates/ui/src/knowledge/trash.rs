use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, Window, div};

use super::Knowledge;
use super::store::Trashed;
use crate::motion;
use crate::style::Palette;
use crate::workspace::MOBILE;

impl Knowledge {
    pub(super) fn render_trash_head(
        &self,
        open: bool,
        count: usize,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover = palette.hover;
        let head = h_flex()
            .id("kg-trash")
            .map(|head| if MOBILE { head.h_10() } else { head.h_7() })
            .mt_3()
            .px_2()
            .gap_2()
            .rounded_lg()
            .text_sm()
            .text_color(palette.muted)
            .child(
                div()
                    .flex()
                    .child(motion::chevron("kg-trash-chevron", open)),
            )
            .child(div().flex_1().child("Trash"))
            .child(div().text_xs().child(SharedString::from(count.to_string())))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.trash_open = !this.trash_open;
                this.armed = None;
                cx.notify();
            }));

        motion::hovered("kg-trash-hover", head, window, cx, move |head, t| {
            head.bg(hover.opacity(t))
        })
        .into_any_element()
    }

    pub(super) fn render_trashed(
        &self,
        item: &Trashed,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slot = item.slot.clone();
        let armed = self.armed.as_ref().is_some_and(|(armed, _)| *armed == slot);
        let shown = motion::presence(
            SharedString::from(format!("kg-purge/{slot}")),
            Some(armed),
            window,
            cx,
        );
        let purge = motion::slot(shown, |armed| {
            let slot = slot.clone();
            let button = Button::new(SharedString::from(format!("kg-purge/{slot}/{armed}")))
                .xsmall()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.purge_trashed(&slot, cx)));
            if *armed {
                button.danger().label("Delete").into_any_element()
            } else {
                button
                    .ghost()
                    .icon(Icon::new(IconName::Trash))
                    .into_any_element()
            }
        });
        let restored = slot.clone();

        h_flex()
            .id(SharedString::from(format!("kg-trashed/{slot}")))
            .map(|row| if MOBILE { row.h_10() } else { row.h_7() })
            .pl_6()
            .pr_1()
            .gap_2()
            .text_sm()
            .text_color(palette.muted)
            .child(Icon::new(IconName::FileX).size_3p5())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(item.title.clone())),
            )
            .child(
                Button::new(SharedString::from(format!("kg-restore/{slot}")))
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::ArchiveRestore))
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.restore_trashed(&restored, cx)),
                    ),
            )
            .child(purge)
            .into_any_element()
    }
}
