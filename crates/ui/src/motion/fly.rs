use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, ElementId, GlobalElementId, InspectorElementId, LayoutId, Pixels,
    Window, point, px,
};

const FLIGHT: Duration = Duration::from_millis(380);

pub struct Fly {
    from: Option<(Pixels, Instant)>,
    child: AnyElement,
}

pub fn fly(from: Option<(Pixels, Instant)>, child: impl IntoElement) -> Fly {
    Fly {
        from,
        child: child.into_any_element(),
    }
}

impl IntoElement for Fly {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Fly {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let t = self.from.map_or(1., |(_, since)| {
            since.elapsed().as_secs_f32() / FLIGHT.as_secs_f32()
        });
        let Some((top, _)) = self.from.filter(|_| t < 1. && !cx.reduce_motion()) else {
            self.child.prepaint(window, cx);
            return;
        };

        let eased = 1. - (1. - t).powi(3);
        let offset = point(px(0.), (top - bounds.origin.y) * (1. - eased));
        window.request_animation_frame();
        window.with_element_offset(offset, |window| {
            self.child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}
