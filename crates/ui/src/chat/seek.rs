use std::time::Instant;

use gpui_kit::{FollowMode, ListOffset, ListState, Window, px};

use crate::smooth;

#[derive(Clone, Copy)]
pub enum Target {
    Item(usize),
    End,
}

impl Target {
    pub fn top(self, list: &ListState) -> ListOffset {
        let item_ix = match self {
            Target::Item(ix) => ix,
            Target::End => list.item_count(),
        };

        ListOffset {
            item_ix,
            offset_in_item: px(0.),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Seek {
    pub target: Target,
    left: ListOffset,
    last: Option<Instant>,
}

impl Seek {
    pub fn new(target: Target, list: &ListState) -> Self {
        Self {
            target,
            left: list.logical_scroll_top(),
            last: None,
        }
    }

    pub fn step(self, list: &ListState, window: &mut Window) -> Option<Self> {
        if list.logical_scroll_top() != self.left {
            return None;
        }

        let viewport = list.viewport_bounds();
        let far = viewport.size.height * 4.;
        let offset = -list.scroll_px_offset_for_scrollbar().y;
        let max = list.max_offset_for_scrollbar().y;
        let goal = match self.target {
            Target::End => max,
            Target::Item(ix) => match list.bounds_for_item(ix) {
                Some(bounds) => offset + bounds.top() - viewport.top(),
                None if ix < self.left.item_ix => offset - far,
                None => offset + far,
            },
        };
        let remaining = goal.clamp(px(0.), max) - offset;

        if remaining.abs() < px(1.) {
            match self.target {
                Target::End => list.set_follow_mode(FollowMode::Tail),
                Target::Item(_) => list.scroll_to(self.target.top(list)),
            }
            return None;
        }

        let now = Instant::now();
        let elapsed = self
            .last
            .map_or(smooth::FRAME, |last| (now - last).as_secs_f32());
        list.scroll_by(smooth::ease(remaining, elapsed));
        window.request_animation_frame();

        Some(Self {
            left: list.logical_scroll_top(),
            last: Some(now),
            ..self
        })
    }
}

// gpui re-engages a paused tail while unmeasured items below count as zero height, yanking the view down
pub fn hold_tail(list: &ListState, nudged: bool) {
    if !list.is_following_tail() {
        list.set_follow_mode(FollowMode::Normal);
    }
    let offset = -list.scroll_px_offset_for_scrollbar().y;
    let bottom = offset >= list.max_offset_for_scrollbar().y - px(1.);
    if nudged && bottom && !list.is_following_tail() {
        list.set_follow_mode(FollowMode::Tail);
    }
}
