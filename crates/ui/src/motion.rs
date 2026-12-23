use std::collections::{HashMap, HashSet};
use std::f32::consts::FRAC_PI_2;
use std::hash::Hash;
use std::panic::Location;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationElement, AnimationExt, AnyElement, App, AvailableSpace, Bounds,
    ContentMask, Div, ElementId, GlobalElementId, Hsla, InspectorElementId, Interactivity,
    LayoutId, Pixels, Role, Size, SpringAnimation, SpringAnimationElement, SpringConfig, Stateful,
    Style, StyleRefinement, Window, accesskit, div, ease_out_quint, point, px, size,
};

mod busy;
mod fly;
mod reveal;
mod tween;

pub use busy::{pulse, spinner, sweep};
pub use fly::fly;
use reveal::{Extent, Pin, Reveal, between};
pub use tween::tween;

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
    fade(element, id)
}

pub fn chevron(id: impl Into<ElementId>, open: bool) -> SpringAnimationElement<Icon> {
    Icon::new(IconName::ChevronRight)
        .size_3p5()
        .with_spring(id, spring(open), |icon, phase| {
            icon.rotate(gpui_kit::radians(phase.0 * FRAC_PI_2))
        })
}

pub fn arrive<E: Styled>(element: E, since: Option<Instant>, window: &mut Window, cx: &App) -> E {
    let Some(since) = since else {
        return element;
    };
    let level = level(since, false, Instant::now(), cx.reduce_motion());
    if level >= 1. {
        return element;
    }

    window.request_animation_frame();
    element.opacity(level)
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

pub const EXIT: Duration = Duration::from_millis(160);

const AXIS: f32 = 30.;

static SERIAL: AtomicUsize = AtomicUsize::new(0);

pub struct Phase<T> {
    pub value: T,
    pub level: f32,
    pub leaving: bool,
    overlay: bool,
    serial: usize,
    extent: Extent,
    base: Size<Pixels>,
}

struct Entry<K, T> {
    key: K,
    value: T,
    since: Instant,
    from: f32,
    leaving: bool,
    serial: usize,
    extent: Extent,
    base: Size<Pixels>,
}

impl<K, T> Entry<K, T> {
    fn new(key: K, value: T, now: Instant, from: f32) -> Self {
        Self {
            key,
            value,
            since: now,
            from,
            leaving: false,
            serial: SERIAL.fetch_add(1, Ordering::Relaxed),
            extent: Extent::default(),
            base: Size::default(),
        }
    }

    fn level(&self, now: Instant, reduce: bool) -> f32 {
        if reduce {
            return if self.leaving { 0. } else { 1. };
        }
        let duration = if self.leaving { EXIT } else { ENTER };
        let progress =
            (now.duration_since(self.since).as_secs_f32() / duration.as_secs_f32()).min(1.);
        let eased = ease_out_quint()(progress);

        if self.leaving {
            self.from * (1. - eased)
        } else {
            self.from + (1. - self.from) * eased
        }
    }

    fn turn(&mut self, leaving: bool, now: Instant, reduce: bool) {
        if self.leaving != leaving {
            self.from = self.level(now, reduce);
            self.since = now;
            self.leaving = leaving;
            self.base = Size::default();
        }
    }

    fn shown(&self, now: Instant, reduce: bool) -> Size<Pixels> {
        between(self.base, self.extent.get(), self.level(now, reduce))
    }

    fn grow_from(&mut self, shown: Size<Pixels>) {
        let left = 1. - self.from;
        if left > 0. {
            let extent = self.extent.get();
            self.base = size(
                (shown.width - extent.width * self.from) / left,
                (shown.height - extent.height * self.from) / left,
            );
        }
    }

    fn gone(&self, now: Instant, reduce: bool) -> bool {
        self.leaving && (reduce || now.duration_since(self.since) >= EXIT)
    }
}

struct Track<K, T> {
    primed: bool,
    entries: Vec<Entry<K, T>>,
}

impl<K, T> Default for Track<K, T> {
    fn default() -> Self {
        Self {
            primed: false,
            entries: Vec::new(),
        }
    }
}

impl<K, T: Clone> Track<K, T> {
    fn arrival(&mut self) -> f32 {
        if std::mem::replace(&mut self.primed, true) {
            0.
        } else {
            1.
        }
    }

    fn phases(&mut self, now: Instant, reduce: bool, crossfade: bool) -> Vec<Phase<T>> {
        self.entries.retain(|entry| !entry.gone(now, reduce));
        let shown = self.entries.iter().any(|entry| !entry.leaving);

        self.entries
            .iter()
            .map(|entry| Phase {
                value: entry.value.clone(),
                level: entry.level(now, reduce),
                leaving: entry.leaving,
                overlay: crossfade && entry.leaving && shown,
                serial: entry.serial,
                extent: entry.extent.clone(),
                base: entry.base,
            })
            .collect()
    }
}

pub fn level(since: Instant, leaving: bool, now: Instant, reduce: bool) -> f32 {
    let entry = Entry {
        key: (),
        value: (),
        since,
        from: if leaving { 1. } else { 0. },
        leaving,
        serial: 0,
        extent: Extent::default(),
        base: Size::default(),
    };

    entry.level(now, reduce)
}

fn animate<T>(phases: &[Phase<T>], window: &Window) {
    if phases.iter().any(|phase| phase.leaving || phase.level < 1.) {
        window.request_animation_frame();
    }
}

pub fn presence_by<K: PartialEq + 'static, T: Clone + 'static>(
    id: impl Into<ElementId>,
    current: Option<(K, T)>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<Phase<T>> {
    let reduce = cx.reduce_motion();
    let now = Instant::now();
    let track = window.use_keyed_state(id, cx, |_, _| Track::<K, T>::default());
    let phases = track.update(cx, |track, _| {
        let from = track.arrival();
        let (key, value) = match current {
            Some((key, value)) => (Some(key), Some(value)),
            None => (None, None),
        };
        let before = (track.entries.iter())
            .find(|entry| !entry.leaving && key.as_ref() != Some(&entry.key))
            .map(|entry| entry.shown(now, reduce));
        for entry in &mut track.entries {
            let leaving = key.as_ref() != Some(&entry.key);
            entry.turn(leaving, now, reduce);
        }
        if let (Some(key), Some(value)) = (key, value) {
            let at = match track.entries.iter().position(|entry| entry.key == key) {
                Some(at) => {
                    track.entries[at].value = value;
                    at
                }
                None => {
                    track.entries.push(Entry::new(key, value, now, from));
                    track.entries.len() - 1
                }
            };
            if let Some(before) = before {
                track.entries[at].grow_from(before);
            }
        }
        track.entries.sort_by_key(|entry| !entry.leaving);

        track.phases(now, reduce, true)
    });
    animate(&phases, window);

    phases
}

pub fn presence<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    value: Option<T>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<Phase<T>> {
    presence_by(id, value.map(|value| (value.clone(), value)), window, cx)
}

pub fn presence_list<K: Hash + Eq + Clone + 'static, T: Clone + 'static>(
    id: impl Into<ElementId>,
    items: Vec<(K, T)>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<Phase<T>> {
    let reduce = cx.reduce_motion();
    let now = Instant::now();
    let track = window.use_keyed_state(id, cx, |_, _| Track::<K, T>::default());
    let phases = track.update(cx, |track, _| {
        let from = track.arrival();
        let wanted: HashSet<K> = items.iter().map(|(key, _)| key.clone()).collect();
        let mut known = HashMap::new();
        let mut gone = Vec::new();
        for (index, mut entry) in std::mem::take(&mut track.entries).into_iter().enumerate() {
            if wanted.contains(&entry.key) {
                known.insert(entry.key.clone(), entry);
            } else {
                entry.turn(true, now, reduce);
                gone.push((index, entry));
            }
        }

        let mut seen = HashSet::new();
        let mut merged: Vec<_> = items
            .into_iter()
            .filter(|(key, _)| seen.insert(key.clone()))
            .map(|(key, value)| match known.remove(&key) {
                Some(mut entry) => {
                    entry.turn(false, now, reduce);
                    entry.value = value;
                    entry
                }
                None => Entry::new(key, value, now, from),
            })
            .collect();
        for (index, entry) in gone {
            merged.insert(index.min(merged.len()), entry);
        }
        track.entries = merged;

        track.phases(now, reduce, false)
    });
    animate(&phases, window);

    phases
}

#[derive(Clone, Copy, PartialEq)]
enum Fit {
    Inline,
    Wide,
    Fill,
}

fn shell<T>(phase: &Phase<T>, element: impl IntoElement, fit: Fit) -> Stateful<Div> {
    let shell = div()
        .id(("presence", phase.serial))
        .opacity(phase.level)
        .when(fit == Fit::Wide, |shell| shell.w_full())
        .when(fit == Fit::Fill, |shell| shell.size_full())
        .child(element)
        .when(phase.leaving, |shell| {
            shell.child(div().absolute().inset_0().occlude())
        });

    if phase.overlay {
        shell.absolute().top_0().left_0()
    } else {
        shell.relative()
    }
}

fn unfold<T>(phase: &Phase<T>, pin: Pin, shell: Stateful<Div>) -> AnyElement {
    Reveal {
        extent: phase.extent.clone(),
        base: phase.base,
        level: if phase.overlay { 1. } else { phase.level },
        pin,
        child: shell.into_any_element(),
    }
    .into_any_element()
}

pub fn show<T>(phase: &Phase<T>, element: impl IntoElement) -> Stateful<Div> {
    shell(phase, element, Fit::Inline)
}

pub fn row<T>(phase: &Phase<T>, element: impl IntoElement) -> AnyElement {
    unfold(phase, Pin::Top, shell(phase, element, Fit::Wide))
}

pub fn sink<T>(phase: &Phase<T>, element: impl IntoElement) -> AnyElement {
    unfold(phase, Pin::Bottom, shell(phase, element, Fit::Wide))
}

pub fn slot<T>(phases: Vec<Phase<T>>, mut render: impl FnMut(&T) -> AnyElement) -> Div {
    div().relative().children(
        phases
            .iter()
            .map(|phase| shell(phase, render(&phase.value), Fit::Inline)),
    )
}

pub fn inline<T>(phases: Vec<Phase<T>>, mut render: impl FnMut(&T) -> AnyElement) -> Div {
    div()
        .relative()
        .whitespace_nowrap()
        .children(phases.iter().map(|phase| {
            unfold(
                phase,
                Pin::Left,
                shell(phase, render(&phase.value), Fit::Inline),
            )
        }))
}

pub fn band<T>(phases: Vec<Phase<T>>, mut render: impl FnMut(&T) -> AnyElement) -> Div {
    div()
        .relative()
        .w_full()
        .children(phases.iter().map(|phase| {
            let page = unfold(
                phase,
                Pin::Top,
                shell(phase, render(&phase.value), Fit::Wide),
            );

            if phase.overlay {
                let clip = div().absolute().inset_0().overflow_hidden();
                clip.child(page).into_any_element()
            } else {
                page
            }
        }))
}

pub fn blend<T>(phases: Vec<Phase<T>>, mut render: impl FnMut(&T) -> AnyElement) -> Div {
    div()
        .relative()
        .w_full()
        .children(phases.iter().map(|phase| {
            let shell = div()
                .id(("presence", phase.serial))
                .w_full()
                .opacity(phase.level)
                .child(render(&phase.value));

            if phase.overlay {
                shell.absolute().top_0().left_0()
            } else {
                shell
            }
        }))
}

pub fn dock<T>(phases: Vec<Phase<T>>, mut render: impl FnMut(&T) -> AnyElement) -> Div {
    div()
        .relative()
        .w_full()
        .children(phases.iter().map(|phase| {
            let shell = shell(phase, render(&phase.value), Fit::Wide);
            let shell = if phase.overlay {
                shell.top_auto().bottom_0()
            } else {
                shell
            };

            unfold(phase, Pin::Top, shell)
        }))
}

pub fn stage<T>(phases: Vec<Phase<T>>, mut render: impl FnMut(&T) -> AnyElement) -> Div {
    div().relative().size_full().children(
        phases
            .iter()
            .map(|phase| shell(phase, render(&phase.value), Fit::Fill)),
    )
}

pub fn swap<T>(phases: Vec<Phase<T>>, veil: Hsla, mut render: impl FnMut(&T) -> AnyElement) -> Div {
    let shown = phases.iter().find(|phase| !phase.leaving);

    div()
        .relative()
        .size_full()
        .children(shown.or(phases.first()).map(|phase| {
            div()
                .id(("presence", phase.serial))
                .size_full()
                .child(render(&phase.value))
                .when(phase.level < 1., |page| {
                    page.child(
                        div()
                            .absolute()
                            .inset_0()
                            .bg(veil)
                            .opacity(1. - phase.level),
                    )
                })
        }))
}

pub fn axis<T>(
    phases: Vec<Phase<T>>,
    deeper: impl Fn(&T) -> bool,
    mut render: impl FnMut(&T) -> AnyElement,
) -> Div {
    div()
        .relative()
        .size_full()
        .overflow_hidden()
        .children(phases.iter().map(|phase| {
            let side = if deeper(&phase.value) { 1. } else { -1. };

            div()
                .id(("axis", phase.serial))
                .absolute()
                .top_0()
                .left(px(side * AXIS * (1. - phase.level)))
                .size_full()
                .opacity(phase.level)
                .child(render(&phase.value))
                .when(phase.leaving, |shell| {
                    shell.child(div().absolute().inset_0().occlude())
                })
        }))
}

pub fn hovering(
    id: impl Into<ElementId>,
    window: &mut Window,
    cx: &mut App,
) -> (bool, impl Fn(&bool, &mut Window, &mut App) + 'static) {
    let state = window.use_keyed_state(id, cx, |_, _| false);
    // a finger that scrolls stays "over" one spot, and every row that passes there would light up
    let on = *state.read(cx) && !crate::touch::panning();
    let track = move |hover: &bool, _: &mut Window, cx: &mut App| {
        let hover = *hover;
        state.update(cx, |on, cx| {
            if *on != hover {
                *on = hover;
                cx.notify();
            }
        });
    };

    (on, track)
}

pub fn hovered<E: StatefulInteractiveElement + IntoElement + 'static>(
    id: impl Into<ElementId>,
    element: E,
    window: &mut Window,
    cx: &mut App,
    animator: impl Fn(E, f32) -> E + 'static,
) -> SpringAnimationElement<E> {
    let id = id.into();
    let (on, track) = hovering(id.clone(), window, cx);

    element
        .on_hover(track)
        .with_spring(id, spring(on), move |element, phase| {
            animator(element, phase.0.clamp(0., 1.))
        })
}

pub fn mix(from: Hsla, to: Hsla, amount: f32) -> Hsla {
    from.blend(to.opacity(amount.clamp(0., 1.)))
}

pub struct Edge<E> {
    element: E,
}

pub fn edge<E: Element + Styled>(element: E) -> Edge<E> {
    Edge { element }
}

impl<E: Element + Styled> IntoElement for Edge<E> {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl<E: Element + Styled> Element for Edge<E> {
    type RequestLayoutState = E::RequestLayoutState;
    type PrepaintState = E::PrepaintState;

    fn id(&self) -> Option<ElementId> {
        self.element.id()
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        self.element.source_location()
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.element.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.element
            .prepaint(id, inspector_id, bounds, layout, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let level = crate::smooth::fade(bounds, window.content_mask().bounds);
        if level < 1. {
            let style = self.element.style();
            style.opacity = Some(style.opacity.unwrap_or(1.) * level);
        }
        self.element
            .paint(id, inspector_id, bounds, layout, prepaint, window, cx);
    }

    fn a11y_role(&self) -> Option<Role> {
        self.element.a11y_role()
    }

    fn write_a11y_info(&self, node: &mut accesskit::Node) {
        self.element.write_a11y_info(node)
    }
}

impl<E: Element + Styled> Styled for Edge<E> {
    fn style(&mut self) -> &mut StyleRefinement {
        self.element.style()
    }
}

impl<E: Element + Styled + ParentElement> ParentElement for Edge<E> {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.element.extend(elements)
    }
}

impl<E: Element + Styled + InteractiveElement> InteractiveElement for Edge<E> {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.element.interactivity()
    }
}

impl<E: Element + Styled + StatefulInteractiveElement> StatefulInteractiveElement for Edge<E> {}

pub fn pressed<E: InteractiveElement + IntoElement + 'static>(
    id: impl Into<ElementId>,
    element: E,
    window: &mut Window,
    cx: &mut App,
    animator: impl Fn(E, f32) -> E + 'static,
) -> SpringAnimationElement<E> {
    let id = id.into();
    let state = window.use_keyed_state(id.clone(), cx, |_, _| false);
    let on = *state.read(cx);
    let hold = move |held: bool| {
        let state = state.clone();
        move |cx: &mut App| {
            state.update(cx, |on, cx| {
                if *on != held {
                    *on = held;
                    cx.notify();
                }
            })
        }
    };
    let (down, up, out) = (hold(true), hold(false), hold(false));

    element
        .on_mouse_down(gpui_kit::MouseButton::Left, move |_, _, cx| down(cx))
        .on_mouse_up(gpui_kit::MouseButton::Left, move |_, _, cx| up(cx))
        .on_mouse_up_out(gpui_kit::MouseButton::Left, move |_, _, cx| out(cx))
        .with_spring(id, spring(on), move |element, phase| {
            animator(element, phase.0.clamp(0., 1.))
        })
}

pub struct Glide {
    id: ElementId,
    child: AnyElement,
}

pub fn glide(id: impl Into<ElementId>, child: impl IntoElement) -> Glide {
    Glide {
        id: id.into(),
        child: child.into_any_element(),
    }
}

#[derive(Clone, Copy)]
struct GlideState {
    size: Option<Size<Pixels>>,
    from: Pixels,
    since: Instant,
}

impl GlideState {
    fn new(now: Instant) -> Self {
        Self {
            size: None,
            from: px(0.),
            since: now,
        }
    }

    fn width(&self, now: Instant, reduce: bool) -> Pixels {
        let Some(size) = self.size else {
            return px(0.);
        };
        let t = (now - self.since).as_secs_f32() / ENTER.as_secs_f32();
        if reduce || t >= 1. {
            return size.width;
        }

        let eased = 1. - (1. - t).powi(3);

        self.from + (size.width - self.from) * eased
    }
}

impl IntoElement for Glide {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Glide {
    type RequestLayoutState = bool;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let now = Instant::now();
        let reduce = cx.reduce_motion();
        let state = id.map_or(GlideState::new(now), |id| {
            window.with_element_state(id, |state: Option<GlideState>, _| {
                let state = state.unwrap_or(GlideState::new(now));
                (state, state)
            })
        });
        if state.size.is_none() {
            return (self.child.request_layout(window, cx), false);
        }
        let style = Style {
            flex_shrink: 0.,
            size: size(
                state.width(now, reduce).into(),
                state.size.map_or(px(0.), |size| size.height).into(),
            ),
            ..Style::default()
        };

        (window.request_layout(style, None, cx), true)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        known: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        if !*known {
            if let Some(id) = id {
                window.with_element_state(id, |state: Option<GlideState>, _| {
                    let mut state = state.unwrap_or(GlideState::new(Instant::now()));
                    state.from = bounds.size.width;
                    state.size = Some(bounds.size);
                    ((), state)
                });
            }
            self.child.prepaint(window, cx);
            return;
        }
        let measured = self.child.layout_as_root(
            size(AvailableSpace::MaxContent, AvailableSpace::MinContent),
            window,
            cx,
        );
        let now = Instant::now();
        let reduce = cx.reduce_motion();
        let moving = id.is_some_and(|id| {
            window.with_element_state(id, |state: Option<GlideState>, _| {
                let mut state = state.unwrap_or(GlideState::new(now));
                let changed = state.size != Some(measured);
                if changed {
                    state.from = state.width(now, reduce);
                    state.size = Some(measured);
                    state.since = now;
                }
                (changed || state.width(now, reduce) != measured.width, state)
            })
        });
        if moving {
            window.request_animation_frame();
        }

        let origin = point(bounds.right() - measured.width, bounds.origin.y);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            self.child.prepaint_at(origin, window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            self.child.paint(window, cx);
        });
    }
}
