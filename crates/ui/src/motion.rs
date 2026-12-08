use std::f32::consts::FRAC_PI_2;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationElement, AnimationExt, App, ElementId, Hsla, SpringAnimation,
    SpringAnimationElement, SpringConfig, Window, ease_out_quint, px, rems,
};

pub const ENTER: Duration = Duration::from_millis(220);

const SPRING: SpringConfig = SpringConfig::new(420., 40., 1.);

pub fn spring<T: gpui_kit::SpringTarget>(target: T) -> SpringAnimation<T> {
    SpringAnimation::new(SPRING).to(target)
}

pub fn fade<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
) -> AnimationElement<E> {
    element.with_animation(
        id,
        Animation::new(ENTER).with_easing(ease_out_quint()),
        |element, delta| element.opacity(delta),
    )
}

pub fn rise<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
) -> AnimationElement<E> {
    element.with_animation(
        id,
        Animation::new(ENTER).with_easing(ease_out_quint()),
        |element, delta| element.opacity(delta).relative().top(px(8. * (1. - delta))),
    )
}

pub fn chevron(id: impl Into<ElementId>, open: bool) -> SpringAnimationElement<Icon> {
    Icon::new(IconName::ChevronRight)
        .size_3p5()
        .with_spring(id, spring(open), |icon, phase| {
            icon.rotate(gpui_kit::radians(phase.0 * FRAC_PI_2))
        })
}

pub fn young(since: Option<Instant>) -> Option<f32> {
    let elapsed = since?.elapsed();

    (elapsed < ENTER).then(|| ease_out_quint()(elapsed.as_secs_f32() / ENTER.as_secs_f32()))
}

pub fn settle<E: Styled>(element: E, delta: f32, window: &mut Window, cx: &App) -> E {
    if cx.reduce_motion() {
        return element;
    }

    window.request_animation_frame();
    element
        .opacity(delta)
        .relative()
        .top(rems(0.5 * (1. - delta)))
}

pub fn highlight(id: impl Into<ElementId>, on: bool, color: Hsla) -> impl IntoElement {
    gpui_kit::div()
        .absolute()
        .inset_0()
        .rounded_lg()
        .bg(color)
        .with_spring(id, spring(on), |layer, phase| {
            layer.opacity(phase.0.clamp(0., 1.))
        })
}
