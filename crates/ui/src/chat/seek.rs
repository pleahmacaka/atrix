use std::time::Instant;

use gpui_kit::{FollowMode, ListOffset, ListState, Window, px};

use crate::smooth;

const LEAD: f32 = 48.;

pub const SLACK: f32 = 2.;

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
    instant: bool,
}

impl Seek {
    pub fn new(target: Target, list: &ListState, instant: bool) -> Self {
        Self {
            target,
            left: list.logical_scroll_top(),
            last: None,
            instant,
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
                Some(bounds) => offset + bounds.top() - viewport.top() - px(LEAD),
                None if self.instant => {
                    list.scroll_to(self.target.top(list));
                    window.request_animation_frame();

                    return Some(Self {
                        left: list.logical_scroll_top(),
                        ..self
                    });
                }
                None if ix < self.left.item_ix => offset - far,
                None => offset + far,
            },
        };
        let remaining = goal.clamp(px(0.), max) - offset;

        if remaining.abs() < px(1.) {
            if matches!(self.target, Target::End) {
                list.set_follow_mode(FollowMode::Tail);
            }
            return None;
        }
        if self.instant {
            list.scroll_by(remaining);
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

pub fn reading(list: &ListState) -> ListOffset {
    let mut top = list.logical_scroll_top();
    let line = list.viewport_bounds().top() + px(LEAD + SLACK / 2.);

    while let Some(bounds) = list.bounds_for_item(top.item_ix) {
        if bounds.bottom() > line {
            top.offset_in_item = (line - bounds.top()).max(px(0.));
            break;
        }
        top.item_ix += 1;
    }

    top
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
