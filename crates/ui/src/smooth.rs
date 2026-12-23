use std::cell::Cell;
use std::panic::Location;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, DispatchPhase, Div, ElementId, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InspectorElementId, LayoutId, ListState, Pixels, ScrollDelta,
    ScrollEvent, ScrollHandle, Stateful, StyleRefinement, Window, fill, linear_color_stop,
    linear_gradient, point, px, size,
};

use crate::style::Palette;

const FADE: f32 = 40.;

const LINE: f32 = 36.;

const GLIDE: f32 = 0.07;

pub const FRAME: f32 = 1. / 60.;

const SNAP: f32 = 2.;

const EDGE: f32 = 20.;

const SHADE: f32 = 40.;

static BAND: AtomicU32 = AtomicU32::new(NO_BAND);

const NO_BAND: u32 = u32::MAX;

static DEPTH: AtomicU32 = AtomicU32::new(0);

pub fn ease(pending: Pixels, elapsed: f32) -> Pixels {
    if pending.abs() < px(SNAP) {
        pending
    } else {
        pending * (1. - (-elapsed / GLIDE).exp())
    }
}

fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

pub fn fade(bounds: Bounds<Pixels>, clip: Bounds<Pixels>) -> f32 {
    let band = match BAND.load(Ordering::Relaxed) {
        NO_BAND => FADE,
        bits => f32::from_bits(bits),
    };
    let span = bounds.size.height.min(px(band));
    if span <= px(0.) {
        return 1.;
    }
    let shown = (bounds.bottom() - clip.top()).min(clip.bottom() - bounds.top()) / span;

    smoothstep(shown)
}

#[derive(Clone)]
pub enum Track {
    Handle(ScrollHandle),
    List(ListState),
}

impl From<ScrollHandle> for Track {
    fn from(handle: ScrollHandle) -> Self {
        Self::Handle(handle)
    }
}

impl From<ListState> for Track {
    fn from(list: ListState) -> Self {
        Self::List(list)
    }
}

impl Track {
    fn offset(&self) -> Pixels {
        match self {
            Self::Handle(handle) => -handle.offset().y,
            Self::List(list) => -list.scroll_px_offset_for_scrollbar().y,
        }
    }

    fn max(&self) -> Pixels {
        match self {
            Self::Handle(handle) => handle.max_offset().y,
            Self::List(list) => list.max_offset_for_scrollbar().y,
        }
    }

    fn room(&self, delta: Pixels) -> Pixels {
        let offset = self.offset();

        delta.min(self.max() - offset).max(-offset)
    }

    pub fn by(&self, delta: Pixels) -> Pixels {
        let delta = self.room(delta);
        match self {
            Self::Handle(handle) => {
                let current = handle.offset();
                handle.set_offset(point(current.x, current.y - delta));
            }
            Self::List(list) => list.scroll_by(delta),
        }

        delta
    }

    fn bar(&self) -> Scrollbar {
        match self {
            Self::Handle(handle) => Scrollbar::vertical(handle),
            Self::List(list) => Scrollbar::vertical(list),
        }
    }
}

#[derive(Clone)]
pub struct Smooth {
    pending: Rc<Cell<Pixels>>,
    last: Rc<Cell<Option<Instant>>>,
    handle: ScrollHandle,
}

impl Smooth {
    fn step(&self, reduce: bool, window: &mut Window) -> Option<Pixels> {
        let pending = self.pending.get();
        if pending == px(0.) {
            self.last.set(None);
            return None;
        }
        let now = Instant::now();
        let elapsed = self
            .last
            .replace(Some(now))
            .map_or(FRAME, |last| (now - last).as_secs_f32());
        let step = if reduce || pending.abs() < px(SNAP) {
            pending
        } else {
            pending * (1. - (-elapsed / GLIDE).exp())
        };
        self.pending.set(pending - step);
        window.request_animation_frame();

        Some(step)
    }

    pub fn jump(&self, top: Pixels) {
        self.pending.set(px(0.));
        self.last.set(None);
        self.handle.set_offset(point(px(0.), -top));
    }

    pub fn glide(&self, top: Pixels) {
        self.pending.set(top + self.handle.offset().y);
    }

    pub fn reveal_bounds(&self, bounds: Bounds<Pixels>, margin: Pixels) {
        let view = self.handle.bounds();
        let top = bounds.top() - view.top() - self.handle.offset().y;

        self.reveal(top - margin, top + bounds.size.height + margin);
    }

    pub fn reveal(&self, top: Pixels, bottom: Pixels) {
        let target = self.pending.get() - self.handle.offset().y;
        let view = self.handle.bounds().size.height;
        if top < target {
            self.glide(top);
        } else if bottom > target + view {
            self.glide(bottom - view);
        }
    }
}

pub struct Scroll<E> {
    element: E,
    track: Track,
    smooth: Smooth,
    line: Pixels,
    surface: Hsla,
    bar: ElementId,
}

pub fn smooth(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Smooth {
    window
        .use_keyed_state(id, cx, |_, _| Smooth {
            pending: Rc::default(),
            last: Rc::default(),
            handle: ScrollHandle::new(),
        })
        .read(cx)
        .clone()
}

pub fn scroll<E: Element>(
    id: impl Into<ElementId>,
    track: impl Into<Track>,
    element: E,
    window: &mut Window,
    cx: &mut App,
) -> Scroll<E> {
    let id = id.into();
    let smooth = smooth(id.clone(), window, cx);
    let track = track.into();
    if let Some(step) = smooth.step(cx.reduce_motion(), window)
        && (track.by(step) - step).abs() > px(0.5)
    {
        smooth.pending.set(px(0.));
    }

    Scroll {
        element,
        track,
        smooth,
        line: px(LINE),
        surface: Palette::of(cx).panel,
        bar: id,
    }
}

pub fn region(
    id: impl Into<ElementId>,
    element: Stateful<Div>,
    window: &mut Window,
    cx: &mut App,
) -> Scroll<Stateful<Div>> {
    let id = id.into();
    let handle = smooth(id.clone(), window, cx).handle;

    scroll(
        id,
        handle.clone(),
        element.track_scroll(&handle),
        window,
        cx,
    )
}

impl<E> Scroll<E> {
    pub fn line(mut self, line: Pixels) -> Self {
        self.line = line;
        self
    }

    pub fn surface(mut self, surface: Hsla) -> Self {
        self.surface = surface;
        self
    }
}

impl<E: Element> IntoElement for Scroll<E> {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl<E: Element> Element for Scroll<E> {
    type RequestLayoutState = E::RequestLayoutState;
    type PrepaintState = (E::PrepaintState, Hitbox, AnyElement);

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
        let inner = self
            .element
            .prepaint(id, inspector_id, bounds, layout, window, cx);

        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let mut bar = self
            .track
            .bar()
            .id(self.bar.clone())
            .viewport_bounds(bounds)
            .into_any_element();
        bar.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);

        (inner, hitbox, bar)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        (inner, hitbox, bar): &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let band = if self.surface.a < 1. { EDGE } else { 0. };
        let outer = BAND.swap(band.to_bits(), Ordering::Relaxed);
        let nested = DEPTH.fetch_add(1, Ordering::Relaxed) > 0;
        self.element
            .paint(id, inspector_id, bounds, layout, inner, window, cx);
        DEPTH.fetch_sub(1, Ordering::Relaxed);
        BAND.store(outer, Ordering::Relaxed);

        let offset = self.track.offset();
        let rest = self.track.max() - offset;
        let edge = px(SHADE).min(bounds.size.height / 2.);
        let surface = self.surface;
        let shade = |strength: f32| surface.opacity(strength.clamp(0., 1.) * surface.a);
        let top = shade(offset / edge);
        let bottom = shade(rest / edge);
        if top.a > 0. {
            window.paint_quad(fill(
                Bounds::new(bounds.origin, size(bounds.size.width, edge)),
                linear_gradient(
                    180.,
                    linear_color_stop(top, 0.),
                    linear_color_stop(top.opacity(0.), 1.),
                ),
            ));
        }
        if bottom.a > 0. {
            window.paint_quad(fill(
                Bounds::new(
                    point(bounds.left(), bounds.bottom() - edge),
                    size(bounds.size.width, edge),
                ),
                linear_gradient(
                    0.,
                    linear_color_stop(bottom, 0.),
                    linear_color_stop(bottom.opacity(0.), 1.),
                ),
            ));
        }

        bar.paint(window, cx);

        let view = window.current_view();
        let hitbox = hitbox.clone();
        let track = self.track.clone();
        let pending = self.smooth.pending.clone();
        let line = self.line;
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            let ScrollDelta::Lines(lines) = event.delta else {
                return;
            };
            if phase != DispatchPhase::Capture
                || lines.y == 0.
                || track.max() <= px(0.)
                || !hitbox.should_handle_scroll(window)
            {
                return;
            }
            let delta = line * -lines.y;
            let reached = track.offset() + pending.get();
            let room = if delta > px(0.) {
                track.max() - reached
            } else {
                reached
            };
            if nested && room < px(0.5) {
                return;
            }
            if lines.y.fract() == 0. {
                pending.set(track.room(pending.get() + delta));
            } else {
                track.by(pending.replace(px(0.)) + delta);
            }
            cx.stop_propagation();
            cx.notify(view);
        });
    }
}

impl<E: Element + Styled> Styled for Scroll<E> {
    fn style(&mut self) -> &mut StyleRefinement {
        self.element.style()
    }
}
