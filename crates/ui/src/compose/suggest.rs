use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, Rems, ScrollStrategy, Stateful, UniformListScrollHandle, Window, div,
    px, rems, uniform_list,
};

use crate::style::Palette;
use crate::{motion, smooth};

const ROW: Rems = rems(2.125);

const TALL: Rems = rems(18.);

pub enum Key {
    Pass,
    Moved,
    Pick(usize),
}

#[derive(Default)]
pub struct Suggest {
    pick: usize,
    dismissed: Option<String>,
    scroll: UniformListScrollHandle,
}

impl Suggest {
    pub fn open(&self, text: &str) -> bool {
        self.dismissed.as_deref() != Some(text)
    }

    pub fn reset(&mut self) {
        self.pick = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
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
        self.scroll
            .scroll_to_item(self.pick, ScrollStrategy::Nearest);

        Key::Moved
    }

    pub fn render<T: Clone + 'static, V: 'static>(
        &self,
        id: &'static str,
        hits: Vec<T>,
        window: &mut Window,
        cx: &mut Context<V>,
        row: impl Fn(Stateful<Div>, T, &Palette, &mut Context<V>) -> Stateful<Div> + 'static,
    ) -> Vec<AnyElement> {
        let palette = Palette::of(cx);
        let pick = self.pick.min(hits.len().saturating_sub(1));
        let phases = motion::presence_by(
            id,
            (!hits.is_empty()).then(|| ((), (Rc::new(hits), pick))),
            window,
            cx,
        );
        let row = Rc::new(row);

        phases
            .into_iter()
            .map(|phase| {
                let (hits, pick) = phase.value;
                let row = row.clone();
                let count = hits.len();
                let rem = window.rem_size();
                let tall = ROW.to_pixels(rem) * count as f32 + rem * 0.5 + px(2.);
                let rows = cx.processor(move |_, range: Range<usize>, window, cx| {
                    let palette = Palette::of(cx);

                    range
                        .map(|n| {
                            let (hot, track) = motion::hovering((id, n), window, cx);
                            let base = h_flex()
                                .id((id, n))
                                .relative()
                                .w_full()
                                .h(ROW)
                                .px_2p5()
                                .rounded_lg()
                                .text_sm()
                                .cursor_pointer()
                                .on_hover(track)
                                .child(motion::highlight(
                                    ("pick", n),
                                    n == pick || hot,
                                    palette.hover,
                                ));

                            motion::edge(div().w_full().child(row(
                                base,
                                hits[n].clone(),
                                &palette,
                                cx,
                            )))
                        })
                        .collect::<Vec<_>>()
                });
                let body = uniform_list((id, usize::from(phase.leaving)), count, rows)
                    .track_scroll(&self.scroll)
                    .opacity(phase.level)
                    .absolute()
                    .bottom_full()
                    .left_0()
                    .right_0()
                    .h(tall.min(TALL.to_pixels(rem)))
                    .occlude()
                    .p_1()
                    .rounded_xl()
                    .border_1()
                    .border_color(palette.border)
                    .bg(palette.raised)
                    .shadow_lg();
                let handle = self.scroll.0.borrow().base_handle.clone();

                smooth::scroll(id, handle, body, window, cx)
                    .surface(palette.raised)
                    .into_any_element()
            })
            .collect()
    }
}
