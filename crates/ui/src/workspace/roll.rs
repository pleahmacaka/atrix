use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Pixels, UniformList, Window, div, px, uniform_list};

use crate::motion::{self, Phase};

// a hundred shrinking rows fit in one viewport at once, and drawing them all costs the frame
const MOVING: usize = 24;

pub(super) fn roll<T: 'static>(
    id: &'static str,
    phases: Vec<Phase<T>>,
    tail: Pixels,
    height: impl Fn(&T) -> Pixels,
    window: &Window,
    render: impl Fn(&Phase<T>, &mut Window, &mut App) -> AnyElement + 'static,
) -> UniformList {
    // layout rounds to device pixels, so a 1px slot is a different height on a scaled display
    let slot = 1. / window.scale_factor();
    let mut total = px(0.);
    let mut spans = Vec::with_capacity(phases.len());
    for phase in &phases {
        let shown = height(&phase.value) * phase.level;
        spans.push((total, shown));
        total += shown;
    }

    // uniform_list needs one fixed height, and rows change height while they animate, so a slot is one device pixel
    uniform_list(
        id,
        (f32::from(total + tail) / slot).ceil() as usize,
        move |range, window, cx| {
            let (from, to) = (px(range.start as f32 * slot), px(range.end as f32 * slot));
            let first = spans
                .partition_point(|(top, _)| *top <= from)
                .saturating_sub(1);
            let mut moving = 0;
            let rows: Vec<_> = spans[first..]
                .iter()
                .zip(&phases[first..])
                .take_while(|((top, _), _)| *top < to)
                .filter(|(_, phase)| {
                    let still = phase.level >= 1.;
                    moving += usize::from(!still);

                    still || moving <= MOVING
                })
                .map(|(&(top, shown), phase)| {
                    let row = render(phase, window, cx);
                    motion::edge(
                        div()
                            .absolute()
                            .top(top - from)
                            .left_0()
                            .w_full()
                            .when(phase.level < 1., |cell| cell.h(shown).overflow_hidden())
                            .child(motion::show(phase, row).w_full()),
                    )
                })
                .collect();

            vec![div().relative().w_full().h(px(slot)).children(rows)]
        },
    )
}
