use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, SharedString, WeakEntity, Window, div, px};

use super::Workspace;
use super::roll::roll;
use super::sessions::{Placed, Row, live_icon};
use crate::style::Palette;
use crate::{chrome, motion};

pub(super) const RAIL: f32 = 44.;

const CELL: f32 = 32.;

const GAP: f32 = 4.;

impl Workspace {
    pub(super) fn render_rail(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let action = |id: &'static str, icon: IconName| {
            Button::new(id)
                .ghost()
                .small()
                .size(px(CELL))
                .rounded_lg()
                .icon(Icon::new(icon))
                .cursor_pointer()
        };
        let rows = self.rail_rows(cx);
        let phases = motion::presence_list("rail-rows", rows, window, cx);
        let view = cx.entity().downgrade();
        let sessions = roll(
            "rail-sessions",
            phases,
            px(0.),
            |_| px(CELL + GAP),
            window,
            move |phase, _, _| {
                let cell = RailCell {
                    placed: phase.value.clone(),
                    view: view.clone(),
                };

                cell.into_any_element()
            },
        )
        .flex_1()
        .min_h_0()
        .w_full()
        .pt_2();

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
                action("rail-new", IconName::Plus)
                    .on_click(cx.listener(|this, _, window, cx| this.new_session(window, cx))),
            )
            .child(
                action("rail-search", IconName::Search)
                    .on_click(cx.listener(|this, _, window, cx| this.open_finder(window, cx))),
            )
            .child(sessions)
            .child(
                action("rail-settings", IconName::Settings)
                    .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))),
            )
            .into_any_element()
    }
}

#[derive(IntoElement)]
struct RailCell {
    placed: Placed,
    view: WeakEntity<Workspace>,
}

impl RenderOnce for RailCell {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (key, rows, index) = self.placed;
        let Some(Row::Session {
            device,
            entry,
            selected,
            unread,
            ..
        }) = rows.get(index)
        else {
            return div().into_any_element();
        };
        let palette = Palette::of(cx);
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
            .child(live_icon(&key, entry, &palette, window, cx))
            .child(div().absolute().top_neg_1().right_neg_1().child(dot));
        let label = SharedString::from(entry.label());
        let id = SharedString::from(format!("rail/{key}"));
        let (view, device, picked) = (self.view, *device, entry.clone());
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
                *selected,
                palette.selected,
            ))
            .child(badge)
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
            .on_click(move |_, window, cx| {
                let picked = picked.clone();
                let _ = view.update(cx, |this, cx| this.select(device, picked, window, cx));
            });
        let hover = palette.hover;
        let cell = motion::hovered(id, cell, window, cx, move |cell, level| {
            cell.bg(hover.opacity(level))
        });

        h_flex()
            .h(px(CELL + GAP))
            .items_start()
            .justify_center()
            .child(cell)
            .into_any_element()
    }
}
