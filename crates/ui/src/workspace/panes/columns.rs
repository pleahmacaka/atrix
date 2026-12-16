use std::time::{Duration, Instant};

use gpui_kit::component::resizable::ResizableState;
use gpui_kit::{App, Context, Entity, EntityId, Pixels, Window, px};

use super::Clock;
use crate::motion;
use crate::workspace::Workspace;

struct Slide {
    state: Entity<ResizableState>,
    from: Vec<Pixels>,
    to: Vec<Pixels>,
    duration: Duration,
    start: Instant,
}

pub(super) struct Shift<'a> {
    pub(super) state: &'a Entity<ResizableState>,
    pub(super) prev_anchors: &'a [EntityId],
    pub(super) prev_closings: &'a [(usize, Instant)],
    pub(super) anchors: &'a [EntityId],
    pub(super) closings: &'a [(usize, Instant)],
    pub(super) container: Pixels,
    pub(super) clock: &'a Clock,
}

impl Shift<'_> {
    pub(super) fn run(self, window: &mut Window, cx: &mut Context<Workspace>) {
        let count = self.state.read(cx).sizes().len();
        let total = self.anchors.len();
        let live = total.saturating_sub(self.closings.len());
        let wanted = targets(self.container, total, self.closings);
        let reduce = cx.reduce_motion();

        if count == 0 || total == 0 {
            return;
        }

        if count == total {
            let fresh = self
                .closings
                .iter()
                .any(|(_, since)| !self.prev_closings.iter().any(|(_, old)| old == since));
            if fresh && live > 0 && self.container > px(0.) {
                if reduce {
                    self.clock.stop();
                    self.state.update(cx, |state, _| state.clear());
                    return;
                }
                let start = self
                    .closings
                    .iter()
                    .filter(|(_, since)| !self.prev_closings.iter().any(|(_, old)| old == since))
                    .map(|(_, since)| *since)
                    .min()
                    .unwrap_or_else(Instant::now);
                let from = self.state.read(cx).sizes().clone();
                self.clock.slide(
                    Slide {
                        state: self.state.clone(),
                        from,
                        to: wanted,
                        duration: motion::EXIT,
                        start,
                    },
                    window,
                    cx,
                );
                return;
            }

            if self.anchors != self.prev_anchors {
                let old = self.state.read(cx).sizes().clone();
                let mut next = old.clone();
                let mut changed = false;

                for (ix, anchor) in self.anchors.iter().enumerate() {
                    if let Some(at) = self.prev_anchors.iter().position(|known| known == anchor) {
                        if next[ix] != old[at] {
                            next[ix] = old[at];
                        }
                        if at != ix {
                            changed = true;
                        }
                    } else if self.prev_closings.iter().any(|(at, _)| *at == ix) {
                        if next[ix] != px(0.) {
                            next[ix] = px(0.);
                        }
                        changed = true;
                    }
                }

                if changed {
                    if reduce {
                        self.clock.stop();
                        self.state.update(cx, |state, _| state.clear());
                        return;
                    }
                    if next != old {
                        apply_sizes(self.state, &next, window, cx);
                    }
                    if live > 0 && self.container > px(0.) {
                        self.clock.slide(
                            Slide {
                                state: self.state.clone(),
                                from: next,
                                to: wanted,
                                duration: motion::ENTER,
                                start: Instant::now(),
                            },
                            window,
                            cx,
                        );
                    }
                }
            }
            return;
        }

        if reduce {
            self.clock.stop();
            self.state.update(cx, |state, _| state.clear());
            return;
        }

        if count + 1 == total {
            if self.container <= px(0.) {
                self.clock.stop();
                self.state.update(cx, |state, _| state.clear());
                return;
            }
            let insert = inserted_index(self.prev_anchors, self.anchors)
                .unwrap_or(total - 1)
                .min(count);
            self.state.update(cx, |state, cx| {
                state.insert_panel(Some(px(0.)), Some(insert), cx);
            });
            let from = self.state.read(cx).sizes().clone();
            if live > 0 {
                self.clock.slide(
                    Slide {
                        state: self.state.clone(),
                        from,
                        to: wanted,
                        duration: motion::ENTER,
                        start: Instant::now(),
                    },
                    window,
                    cx,
                );
            }
            return;
        }

        if count > total {
            self.clock.stop();
            if count == total + 1 && self.prev_anchors.len() == count {
                let remove = removed_index(self.prev_anchors, self.anchors)
                    .unwrap_or(count - 1)
                    .min(count - 1);
                self.state.update(cx, |state, cx| {
                    state.remove_panel(remove, cx);
                });
                if live > 0 && self.container > px(0.) {
                    let from = self.state.read(cx).sizes().clone();
                    self.clock.slide(
                        Slide {
                            state: self.state.clone(),
                            from,
                            to: wanted,
                            duration: motion::EXIT,
                            start: Instant::now(),
                        },
                        window,
                        cx,
                    );
                }
                return;
            }
            self.state.update(cx, |state, _| state.clear());
            return;
        }

        self.clock.stop();
        self.state.update(cx, |state, _| state.clear());
    }
}

fn targets(container: Pixels, count: usize, closings: &[(usize, Instant)]) -> Vec<Pixels> {
    let closing = |ix: usize| closings.iter().any(|(at, _)| *at == ix);
    let live = (0..count).filter(|ix| !closing(*ix)).count();
    let each = if live == 0 {
        px(0.)
    } else {
        container / live as f32
    };

    (0..count)
        .map(|ix| if closing(ix) { px(0.) } else { each })
        .collect()
}

fn inserted_index(previous: &[EntityId], current: &[EntityId]) -> Option<usize> {
    if current.len() != previous.len() + 1 {
        return None;
    }

    (0..current.len()).find(|&at| {
        current[..at]
            .iter()
            .chain(current[at + 1..].iter())
            .eq(previous.iter())
    })
}

fn removed_index(previous: &[EntityId], current: &[EntityId]) -> Option<usize> {
    if previous.len() != current.len() + 1 {
        return None;
    }

    (0..previous.len()).find(|&at| {
        previous[..at]
            .iter()
            .chain(previous[at + 1..].iter())
            .eq(current.iter())
    })
}

fn apply_sizes(
    state: &Entity<ResizableState>,
    sizes: &[Pixels],
    window: &mut Window,
    cx: &mut App,
) {
    if sizes.len() < 2 {
        return;
    }

    state.update(cx, |state, cx| {
        for (ix, size) in sizes.iter().enumerate().take(sizes.len() - 1) {
            state.resize_panel(ix, *size, window, cx);
        }
    });
}

impl Clock {
    fn stop(&self) {
        self.token.set(self.token.get().wrapping_add(1));
        self.animating.set(false);
    }

    fn slide(&self, slide: Slide, window: &mut Window, cx: &mut Context<Workspace>) {
        let generation = self.token.get().wrapping_add(1);
        self.token.set(generation);
        let Slide {
            state,
            from,
            to,
            duration,
            start,
        } = slide;
        if from.len() < 2 || from.len() != to.len() {
            self.animating.set(false);
            return;
        }
        if cx.reduce_motion() {
            self.animating.set(false);
            apply_sizes(&state, &to, window, cx);
            return;
        }
        if from
            .iter()
            .zip(&to)
            .all(|(a, b)| (a.as_f32() - b.as_f32()).abs() < 0.05)
        {
            self.animating.set(false);
            return;
        }

        self.animating.set(true);
        let task_token = self.token.clone();
        let animating = self.animating.clone();
        window
            .spawn(cx, async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(16))
                        .await;
                    if task_token.get() != generation {
                        return;
                    }
                    let t = (start.elapsed().as_secs_f32() / duration.as_secs_f32()).min(1.);
                    let eased = 1. - (1. - t).powi(3);
                    let done = t >= 1.;
                    let applied = cx.update(|window, cx| {
                        state.update(cx, |state, cx| {
                            for (ix, from) in from.iter().enumerate().take(from.len() - 1) {
                                let value = *from + (to[ix] - *from) * eased;
                                state.resize_panel(ix, value, window, cx);
                            }
                        });
                        if done {
                            animating.set(false);
                        }
                    });
                    if applied.is_err() || done {
                        break;
                    }
                }
            })
            .detach();
    }
}
