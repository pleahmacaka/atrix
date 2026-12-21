use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, Window, div, px};

use super::Workspace;
use super::sessions::{RailSession, live_icon};
use crate::style::Palette;
use crate::{chrome, motion};

pub(super) const RAIL: f32 = 44.;

const CELL: f32 = 32.;

impl Workspace {
    pub(super) fn render_rail(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let action = |id: &'static str, icon: IconName| {
            Button::new(id)
                .ghost()
                .small()
                .icon(Icon::new(icon))
                .cursor_pointer()
        };
        let sessions: Vec<AnyElement> = self
            .rail_sessions(cx)
            .into_iter()
            .map(|session| self.render_rail_session(session, window, cx))
            .collect();

        v_flex()
            .w(px(RAIL))
            .h_full()
            .items_center()
            .gap_1()
            .pt(px(if chrome::merged(cx) {
                chrome::LIP + chrome::ROW + 2.
            } else {
                4.
            }))
            .pb_2()
            .child(
                action("rail-new", IconName::SquarePen)
                    .on_click(cx.listener(|this, _, window, cx| this.new_session(window, cx))),
            )
            .child(
                action("rail-search", IconName::Search)
                    .on_click(cx.listener(|this, _, window, cx| this.open_finder(window, cx))),
            )
            .child(
                v_flex()
                    .id("rail-sessions")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_center()
                    .gap_1()
                    .pt_2()
                    .overflow_y_scroll()
                    .children(sessions),
            )
            .child(
                action("rail-settings", IconName::Settings)
                    .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))),
            )
            .into_any_element()
    }

    fn render_rail_session(
        &self,
        session: RailSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::of(cx);
        let RailSession {
            key,
            device,
            entry,
            selected,
            unread,
        } = session;
        let dots = motion::presence(
            SharedString::from(format!("rail-unread/{key}")),
            unread.then_some(()),
            window,
            cx,
        );
        let tone = palette.unread;
        let dot = motion::slot(dots, move |_| {
            div().size_2().rounded_full().bg(tone).into_any_element()
        });
        let badge = div()
            .relative()
            .flex_none()
            .child(live_icon(&key, &entry, &palette, window, cx))
            .child(div().absolute().top_neg_1().right_neg_1().child(dot));
        let label = SharedString::from(entry.label());
        let id = SharedString::from(format!("rail/{key}"));
        let cell = div()
            .id(id.clone())
            .relative()
            .flex_none()
            .size(px(CELL))
            .flex()
            .items_center()
            .justify_center()
            .rounded_lg()
            .child(motion::highlight(
                SharedString::from(format!("rail-active/{key}")),
                selected,
                palette.selected,
            ))
            .child(badge)
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select(device, entry.clone(), window, cx);
            }));
        let hover = palette.hover;

        motion::hovered(id, cell, window, cx, move |cell, level| {
            cell.bg(hover.opacity(level))
        })
        .into_any_element()
    }
}
