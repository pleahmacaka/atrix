use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, div, px};

use super::Workspace;

pub(super) const RAIL: f32 = 44.;

impl Workspace {
    pub(super) fn render_rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let action = |id: &'static str, icon: IconName| {
            Button::new(id)
                .ghost()
                .small()
                .icon(Icon::new(icon))
                .cursor_pointer()
        };

        v_flex()
            .w(px(RAIL))
            .h_full()
            .items_center()
            .gap_1()
            .pt_1()
            .pb_2()
            .child(
                action("rail-new", IconName::SquarePen)
                    .on_click(cx.listener(|this, _, window, cx| this.new_session(window, cx))),
            )
            .child(
                action("rail-search", IconName::Search)
                    .on_click(cx.listener(|this, _, window, cx| this.open_finder(window, cx))),
            )
            .child(div().flex_1())
            .child(
                action("rail-settings", IconName::Settings)
                    .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))),
            )
            .into_any_element()
    }
}
