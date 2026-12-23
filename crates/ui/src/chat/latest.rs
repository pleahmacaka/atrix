use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Pixels, Window, div, px};

use super::Chat;
use crate::motion;
use crate::style::Palette;

const AWAY: f32 = 240.;

const NUDGE: f32 = 2.;

#[derive(Default)]
pub(super) struct Drift {
    last: Pixels,
    down: bool,
}

impl Chat {
    pub(super) fn render_latest(
        &mut self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let offset = -self.list.scroll_px_offset_for_scrollbar().y;
        let away = self.list.max_offset_for_scrollbar().y - offset;
        let moved = offset - self.drift.last;
        self.drift.last = offset;
        if moved.abs() > px(NUDGE) {
            self.drift.down = moved > px(0.);
        }
        if away < px(AWAY) {
            self.drift.down = false;
        }

        let shown = self.drift.down && self.seek.is_none() && !self.list.is_following_tail();
        let phases = motion::presence("chat-latest", shown.then_some(()), window, cx);
        let (surface, border) = (palette.raised, palette.border);

        div()
            .absolute()
            .bottom_3()
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(motion::slot(phases, |_| {
                div()
                    .occlude()
                    .rounded_full()
                    .bg(surface)
                    .border_1()
                    .border_color(border)
                    .shadow_lg()
                    .child(
                        Button::new("chat-latest")
                            .ghost()
                            .rounded_full()
                            .icon(Icon::new(IconName::ArrowDown))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.seek_end(cx))),
                    )
                    .into_any_element()
            }))
            .into_any_element()
    }
}
