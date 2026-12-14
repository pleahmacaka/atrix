use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, ScrollHandle, Stateful, Window, div, px, rems};

use crate::style::Palette;
use crate::{motion, smooth};

pub enum Key {
    Pass,
    Moved,
    Pick(usize),
}

#[derive(Default)]
pub struct Suggest {
    pick: usize,
    dismissed: Option<String>,
    scroll: ScrollHandle,
}

impl Suggest {
    pub fn open(&self, text: &str) -> bool {
        self.dismissed.as_deref() != Some(text)
    }

    pub fn reset(&mut self) {
        self.pick = 0;
    }

    pub fn key(&mut self, key: &str, text: &str, count: usize) -> Key {
        if count == 0 {
            return Key::Pass;
        }

        let pick = self.pick.min(count - 1);
        match key {
            "up" => self.pick = (pick + count - 1) % count,
            "down" => self.pick = (pick + 1) % count,
            "tab" | "enter" => {
                self.pick = 0;
                return Key::Pick(pick);
            }
            "escape" => self.dismissed = Some(text.to_owned()),
            _ => return Key::Pass,
        }
        self.scroll.scroll_to_item(self.pick);

        Key::Moved
    }

    pub fn render<T: Clone + 'static, V: 'static>(
        &self,
        id: &'static str,
        hits: Vec<T>,
        inset: f32,
        window: &mut Window,
        cx: &mut Context<V>,
        row: impl Fn(Stateful<Div>, T, &Palette, &mut Context<V>) -> Stateful<Div>,
    ) -> Vec<AnyElement> {
        let palette = Palette::of(cx);
        let pick = self.pick.min(hits.len().saturating_sub(1));
        let phases = motion::presence_by(
            id,
            (!hits.is_empty()).then_some(((), (hits, pick))),
            window,
            cx,
        );

        phases
            .into_iter()
            .map(|phase| {
                let (hits, pick) = phase.value;
                let body = v_flex()
                    .id((id, usize::from(phase.leaving)))
                    .opacity(phase.level)
                    .mb(px(motion::LIFT * (1. - phase.level)))
                    .absolute()
                    .bottom_full()
                    .left_0()
                    .right_0()
                    .mx(rems(inset))
                    .max_h(rems(18.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .occlude()
                    .p_1()
                    .rounded_xl()
                    .border_1()
                    .border_color(palette.border)
                    .bg(palette.raised)
                    .shadow_lg()
                    .children(hits.into_iter().enumerate().map(|(n, hit)| {
                        let (hot, track) = motion::hovering((id, n), window, cx);
                        let base = h_flex()
                            .id((id, n))
                            .relative()
                            .px_2p5()
                            .py_1p5()
                            .rounded_lg()
                            .text_sm()
                            .cursor_pointer()
                            .on_hover(track)
                            .child(motion::highlight(
                                ("pick", n),
                                n == pick || hot,
                                palette.hover,
                            ));

                        motion::edge(div().child(row(base, hit, &palette, cx)))
                    }));

                smooth::scroll(id, self.scroll.clone(), body, window, cx)
                    .surface(palette.raised)
                    .into_any_element()
            })
            .collect()
    }
}
