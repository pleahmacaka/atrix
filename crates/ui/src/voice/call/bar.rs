use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Hsla, SharedString, Window, div, px};

use super::{Call, Mood};
use crate::motion;
use crate::style::Palette;

const BARS: usize = 5;

const DOT: f32 = 3.;

const PEAK: f32 = 16.;

const SHAPE: [f32; BARS] = [0.45, 0.75, 1., 0.75, 0.45];

#[derive(IntoElement)]
pub struct Bar {
    call: Entity<Call>,
    epoch: Instant,
}

impl Bar {
    pub fn new(call: Entity<Call>, epoch: Instant) -> Self {
        Self { call, epoch }
    }
}

fn heights(mood: Mood, level: f32, time: f32, still: bool) -> [f32; BARS] {
    std::array::from_fn(|index| {
        let at = index as f32;
        let swing = match mood {
            _ if still => match mood {
                Mood::Speaking => 0.6,
                Mood::Thinking => 0.3,
                Mood::Listening | Mood::Muted => 0.,
            },
            Mood::Listening => level,
            Mood::Thinking => 0.25 + 0.25 * (time * 3. - at * 0.9).sin(),
            Mood::Speaking => {
                0.5 + 0.3 * (time * 9. + at * 1.3).sin() * (0.6 + 0.4 * (time * 2.3 + at).sin())
            }
            Mood::Muted => 0.,
        };

        DOT + PEAK * SHAPE[index] * swing.clamp(0., 1.)
    })
}

fn tint(mood: Mood, palette: &Palette, cx: &App) -> Hsla {
    match mood {
        Mood::Listening => palette.text,
        Mood::Thinking => palette.muted,
        Mood::Speaking => cx.theme().primary,
        Mood::Muted => palette.muted.opacity(0.5),
    }
}

impl RenderOnce for Bar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let call = self.call.read(cx);
        let (mood, level, muted) = (
            call.mood().unwrap_or(Mood::Listening),
            call.level(),
            call.muted(),
        );
        let id = self.call.entity_id().as_u64() as usize;
        let time = self.epoch.elapsed().as_secs_f32();
        let still = cx.reduce_motion();

        let moods = motion::presence_by(
            SharedString::from(format!("call-mood/{id}")),
            Some((mood, mood)),
            window,
            cx,
        );
        let wave = motion::slot(moods, |mood| {
            let color = tint(*mood, &palette, cx);
            h_flex()
                .h(px(DOT + PEAK))
                .gap(px(DOT))
                .items_center()
                .children(heights(*mood, level, time, still).map(|height| {
                    div()
                        .flex_none()
                        .w(px(DOT))
                        .h(px(height))
                        .rounded_full()
                        .bg(color)
                }))
                .into_any_element()
        });

        let mutes = motion::presence(
            SharedString::from(format!("call-mute/{id}")),
            Some(muted),
            window,
            cx,
        );
        let (mute, end) = (self.call.clone(), self.call.clone());
        let mute = motion::slot(mutes, move |muted| {
            let mute = mute.clone();
            let icon = if *muted {
                IconName::MicOff
            } else {
                IconName::Mic
            };

            Button::new(("call-mute", usize::from(*muted)))
                .ghost()
                .small()
                .icon(Icon::new(icon))
                .rounded_full()
                .cursor_pointer()
                .on_click(move |_, _, cx| mute.update(cx, |call, cx| call.toggle_mute(cx)))
                .into_any_element()
        });

        h_flex()
            .gap_1()
            .pl_3()
            .pr_0p5()
            .py_0p5()
            .items_center()
            .rounded_full()
            .border_1()
            .border_color(palette.selected)
            .bg(palette.hover)
            .child(div().pr_1().child(wave))
            .child(mute)
            .child(
                Button::new("call-end")
                    .danger()
                    .small()
                    .icon(Icon::new(IconName::X))
                    .rounded_full()
                    .cursor_pointer()
                    .on_click(move |_, _, cx| end.update(cx, |call, cx| call.end(cx))),
            )
    }
}
