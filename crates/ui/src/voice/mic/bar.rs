use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Icon, Sizable, Size, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Window, div, px};

use super::{HISTORY, Mic, State};
use crate::compose::working;
use crate::style::Palette;

const PEAK: f32 = 18.;

const DOT: f32 = 3.;

#[derive(IntoElement)]
pub struct Bar {
    mic: Entity<Mic>,
}

impl Bar {
    pub fn new(mic: &Entity<Mic>) -> Self {
        Self { mic: mic.clone() }
    }

    fn levels(&self, cx: &App) -> Vec<f32> {
        let history = &self.mic.read(cx).history;
        let quiet = HISTORY.saturating_sub(history.len());
        let still = cx.reduce_motion();

        std::iter::repeat_n(0., quiet)
            .chain(history.iter().map(|level| if still { 0. } else { *level }))
            .collect()
    }
}

impl RenderOnce for Bar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let mic = self.mic.read(cx);
        let finishing = mic.state() == State::Finishing;
        let sending = finishing && mic.send;
        let levels = self.levels(cx);

        let stopping = working(
            "dictation-stop-busy",
            Icon::new(IconName::Square).size_3p5(),
            finishing && !sending,
            Size::Small,
            window,
            cx,
        );
        let delivering = working(
            "dictation-send-busy",
            Icon::new(IconName::ArrowUp).size_3p5(),
            sending,
            Size::Small,
            window,
            cx,
        );

        let (cancel, stop, send) = (self.mic.clone(), self.mic.clone(), self.mic.clone());
        let wave = h_flex()
            .flex_1()
            .min_w_0()
            .h(px(PEAK + DOT))
            .gap(px(DOT))
            .justify_end()
            .items_center()
            .overflow_hidden()
            .children(levels.into_iter().map(|level| {
                div()
                    .flex_none()
                    .w(px(DOT))
                    .h(px(DOT + PEAK * level))
                    .rounded_full()
                    .bg(palette.text.opacity(0.35 + 0.65 * level))
            }));

        h_flex()
            .w_full()
            .gap_2()
            .items_center()
            .child(
                Button::new("dictation-cancel")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::X))
                    .rounded_full()
                    .cursor_pointer()
                    .on_click(move |_, window, cx| {
                        cancel.update(cx, |mic, cx| mic.cancel(window, cx));
                    }),
            )
            .child(wave)
            .child(
                Button::new("dictation-stop")
                    .ghost()
                    .small()
                    .size_6()
                    .p_0()
                    .child(stopping)
                    .rounded_full()
                    .disabled(finishing && !sending)
                    .cursor_pointer()
                    .on_click(move |_, _, cx| stop.update(cx, |mic, cx| mic.finish(false, cx))),
            )
            .child(
                Button::new("dictation-send")
                    .primary()
                    .small()
                    .size_6()
                    .p_0()
                    .child(delivering)
                    .rounded_full()
                    .disabled(sending)
                    .cursor_pointer()
                    .on_click(move |_, _, cx| send.update(cx, |mic, cx| mic.finish(true, cx))),
            )
    }
}
