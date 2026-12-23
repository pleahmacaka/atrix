use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, AnyElement, Context, Div, FollowMode, MouseButton, MouseDownEvent, SharedString,
    Window, div, point, px, rems,
};

use super::Chat;
use super::seek::{self, Seek, Target};
use crate::autoscroll::Autoscroll;
use crate::style::Palette;
use crate::touch::MOBILE;
use crate::transcript::Item;
use crate::{motion, smooth};

const LABEL_WIDTH: f32 = 14.;

const LABEL_STAGGER: f32 = 0.035;

const LABEL_STAGGER_MAX: f32 = 0.45;

const RAIL_WIDTH: f32 = 1.75;

const RAIL_GAP: f32 = 0.25;

const COLUMN: f32 = 45.;

const MARKER_ROW: f32 = 1.5;

const MARKER_VIEW: f32 = 20.;

const OVERSCAN: usize = 4;

pub type Marker = (usize, SharedString);

impl Chat {
    pub(super) fn mark(&mut self) {
        let markers = self
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(ix, &start)| {
                let Some(Item::User(text)) = self.transcript.items.get(start) else {
                    return None;
                };
                let said = self.memo.said(start, text);
                let label = said
                    .body
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .map(|line| SharedString::from(line.to_owned()))
                    .or_else(|| said.files.first().cloned())
                    .unwrap_or_default();

                Some((ix, label))
            })
            .collect();

        self.markers = Rc::new(markers);
    }

    fn rail_inset(&self) -> f32 {
        0.25
    }

    pub(super) fn lane(&self, row: Div) -> Div {
        let left = if self.back { 0.75 } else { 1. };
        let overlap = 0.25;
        let right = if MOBILE {
            left
        } else {
            self.rail_inset() + RAIL_WIDTH + RAIL_GAP - overlap
        };

        row.w_full()
            .max_w(rems(left + COLUMN + right))
            .mx_auto()
            .pl(rems(left))
            .pr(rems(right))
    }

    fn current_marker(&self, markers: &[Marker]) -> Option<usize> {
        if self.list.is_following_tail() {
            return markers.len().checked_sub(1);
        }
        let top = seek::reading(&self.list).item_ix;

        markers
            .iter()
            .rposition(|(ix, _)| *ix <= top)
            .or((!markers.is_empty()).then_some(0))
    }

    pub(super) fn jump(&mut self, ix: usize, cx: &mut Context<Self>) {
        let target = Target::Item(ix);
        self.list.pause_following_tail();
        self.seek = Some(Seek::new(target, &self.list, cx.reduce_motion()));
        cx.notify();
    }

    pub(super) fn seek_end(&mut self, cx: &mut Context<Self>) {
        if cx.reduce_motion() || self.list.is_following_tail() {
            self.list.set_follow_mode(FollowMode::Tail);
        } else {
            self.seek = Some(Seek::new(Target::End, &self.list, false));
        }
        cx.notify();
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let top = match self.seek {
            Some(seek) => seek.target.top(&self.list),
            None => seek::reading(&self.list),
        };
        let target = if forward {
            self.markers.iter().find(|(ix, _)| *ix > top.item_ix)
        } else {
            self.markers.iter().rev().find(|(ix, _)| {
                *ix < top.item_ix || (*ix == top.item_ix && top.offset_in_item > px(seek::SLACK))
            })
        };

        match target.map(|(ix, _)| *ix) {
            Some(ix) => self.jump(ix, cx),
            None if forward => self.seek_end(cx),
            None => self.jump(0, cx),
        }
    }

    pub(super) fn render_rail(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let shown = (!MOBILE && self.markers.len() >= 2 && self.focused_thread().is_none())
            .then(|| ((), self.markers.clone()));

        motion::presence_by("rail", shown, window, cx)
            .into_iter()
            .map(|phase| {
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right(rems(self.rail_inset()))
                    .flex()
                    .items_center()
                    .child(motion::show(
                        &phase,
                        self.render_markers(&phase.value, phase.leaving, palette, window, cx),
                    ))
                    .into_any_element()
            })
            .collect()
    }

    fn render_markers(
        &self,
        markers: &[Marker],
        leaving: bool,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let current = self.current_marker(markers);
        if !leaving {
            cx.on_next_frame(window, move |this, _, cx| {
                if this.current_marker(&this.markers) != current {
                    cx.notify();
                }
            });
        }
        let (labels, track) = motion::hovering("rail-hover", window, cx);
        let anchor = current.unwrap_or(markers.len().saturating_sub(1));
        let (muted, text) = (palette.muted, palette.text);

        let rem = window.rem_size();
        let row = rems(MARKER_ROW).to_pixels(rem);
        let viewport = Some(self.marker_scroll.bounds().size.height)
            .filter(|height| *height > px(0.))
            .unwrap_or_else(|| rems(MARKER_VIEW).to_pixels(rem));
        let scrolled = -self.marker_scroll.offset().y;
        let first = ((scrolled / row).floor().max(0.) as usize).saturating_sub(OVERSCAN);
        let last =
            (((scrolled + viewport) / row).ceil().max(0.) as usize + OVERSCAN).min(markers.len());
        let first = first.min(last);

        let rows = markers[first..last]
            .iter()
            .zip(first..)
            .map(|((ix, label), n)| {
                let on = current == Some(n);
                let ix = *ix;
                let delay = (n.abs_diff(anchor) as f32 * LABEL_STAGGER).min(LABEL_STAGGER_MAX);
                let (hot, track) = motion::hovering(("marker", n), window, cx);

                h_flex()
                    .id(("marker", n))
                    .relative()
                    .on_hover(track)
                    .child(motion::highlight(("marker-hover", n), hot, palette.hover))
                    .justify_end()
                    .items_center()
                    .gap_2()
                    .h_6()
                    .px_1()
                    .rounded_md()
                    .text_sm()
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex_none()
                                    .w(rems(LABEL_WIDTH))
                                    .truncate()
                                    .child(SharedString::from(format!("{}. {label}", n + 1))),
                            )
                            .with_spring(
                                ("marker-label", n),
                                motion::spring(labels),
                                move |cell, phase| {
                                    let shown = ((phase.0 - delay) / (1. - delay)).clamp(0., 1.);
                                    cell.w(rems(LABEL_WIDTH * shown)).opacity(shown)
                                },
                            ),
                    )
                    .child(div().flex_none().h_0p5().rounded_full().with_spring(
                        ("dash", n),
                        motion::spring(on),
                        move |dash, phase| {
                            dash.w(rems(0.625 + 0.375 * phase.0))
                                .bg(motion::mix(muted, text, phase.0))
                        },
                    ))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.jump(ix, cx)))
                    .with_spring(
                        ("marker-tone", n),
                        motion::spring(on || hot),
                        move |row, phase| row.text_color(motion::mix(muted, text, phase.0)),
                    )
            })
            .collect::<Vec<_>>();

        if !labels && let Some(current) = current {
            let top = row * current as f32;
            let goal = if top < scrolled {
                Some(top)
            } else if top + row > scrolled + viewport {
                Some(top + row - viewport)
            } else {
                None
            };
            if let Some(goal) = goal {
                self.marker_scroll.set_offset(point(px(0.), -goal));
            }
        }
        let above = row * first as f32;
        let below = row * (markers.len() - last) as f32;
        let markers = v_flex()
            .id("markers")
            .max_h(rems(MARKER_VIEW))
            .overflow_y_scroll()
            .track_scroll(&self.marker_scroll)
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.rail_scroll = Some(Autoscroll::new(event.position));
                    cx.notify();
                }),
            )
            .child(div().flex_none().h(above))
            .children(rows.into_iter().map(|row| motion::edge(div().child(row))))
            .child(div().flex_none().h(below));
        let markers = smooth::scroll(
            "markers-scroll",
            self.marker_scroll.clone(),
            markers,
            window,
            cx,
        )
        .surface(gpui_kit::black().opacity(0.));

        v_flex()
            .id("rail")
            .occlude()
            .items_end()
            .gap_1()
            .p_1()
            .rounded_xl()
            .border_1()
            .on_hover(track)
            .with_spring("rail-surface", motion::spring(labels), {
                let surface = palette.raised;
                let border = palette.border;
                move |rail, phase| {
                    let shown = phase.0.clamp(0., 1.);
                    rail.bg(surface.opacity(shown))
                        .border_color(border.opacity(shown))
                        .when(shown > 0.5, |rail| rail.shadow_lg())
                }
            })
            .child(markers)
            .child(
                h_flex()
                    .gap_0p5()
                    .with_spring("rail-buttons", motion::spring(labels), |buttons, phase| {
                        let shown = phase.0.clamp(0., 1.);
                        buttons
                            .opacity(shown)
                            .when(shown < 0.05, |buttons| buttons.invisible())
                    })
                    .child(
                        Button::new("previous-prompt")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::ArrowUp))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
                    )
                    .child(
                        Button::new("next-prompt")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::ArrowDown))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
                    ),
            )
    }
}
