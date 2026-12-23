use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable, Size};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ElementId, EntityId, Global, Hsla, Transformation, Window, percentage,
    pulsating_between, relative,
};

use crate::touch::MOBILE;

const TURN: Duration = Duration::from_millis(1000);

const BREATH: Duration = Duration::from_millis(1800);

const SWEEP: Duration = Duration::from_millis(1400);

// every frame redraws the whole window, so endless effects share beats far below monitor rate
const BEAT: Duration = Duration::from_millis(if MOBILE { 66 } else { 33 });

const SLOW: Duration = Duration::from_millis(100);

static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

#[derive(Default)]
struct Waiting(HashMap<Duration, HashSet<EntityId>>);

impl Global for Waiting {}

fn beat(period: Duration, every: Duration, window: &Window, cx: &mut App) -> f32 {
    if cx.reduce_motion() {
        return 0.;
    }

    let waiting = (cx.default_global::<Waiting>().0.entry(every)).or_default();
    let first = waiting.is_empty();
    waiting.insert(window.current_view());
    if first {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(every).await;
            cx.update(|cx| {
                let views = cx.default_global::<Waiting>().0.remove(&every);
                for view in views.into_iter().flatten() {
                    cx.notify(view);
                }
            });
        })
        .detach();
    }

    (EPOCH.elapsed().as_secs_f64() / period.as_secs_f64()).fract() as f32
}

#[derive(IntoElement)]
struct Spinner {
    icon: Icon,
}

impl RenderOnce for Spinner {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let turned = beat(TURN, BEAT, window, cx);

        self.icon
            .transform(Transformation::rotate(percentage(turned)))
    }
}

#[derive(IntoElement)]
struct Pulse<E: Styled + IntoElement + 'static> {
    element: E,
}

impl<E: Styled + IntoElement + 'static> RenderOnce for Pulse<E> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let phase = beat(BREATH, SLOW, window, cx);

        self.element.opacity(pulsating_between(0.5, 1.)(phase))
    }
}

#[derive(IntoElement)]
struct Sweep<E: Styled + IntoElement + 'static> {
    bar: E,
}

impl<E: Styled + IntoElement + 'static> RenderOnce for Sweep<E> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let phase = beat(SWEEP, BEAT, window, cx);

        self.bar.left(relative(1.3 * phase - 0.3))
    }
}

pub fn spinner(size: impl Into<Size>, color: Hsla, window: &Window) -> AnyElement {
    let icon = Icon::new(IconName::Loader)
        .with_size(size)
        .text_color(color);

    if window.is_window_active() {
        Spinner { icon }.into_any_element()
    } else {
        icon.into_any_element()
    }
}

pub fn pulse<E: Styled + IntoElement + 'static>(
    _: impl Into<ElementId>,
    element: E,
    window: &Window,
) -> AnyElement {
    if window.is_window_active() {
        Pulse { element }.into_any_element()
    } else {
        element.into_any_element()
    }
}

pub fn sweep<E: Styled + IntoElement + 'static>(bar: E, window: &Window) -> AnyElement {
    if window.is_window_active() {
        Sweep { bar }.into_any_element()
    } else {
        bar.into_any_element()
    }
}
