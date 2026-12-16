use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, ElementId, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Style, Window, point, px, relative, size,
};

pub struct Sink {
    id: ElementId,
    level: f32,
    child: AnyElement,
}

pub fn sink(id: impl Into<ElementId>, level: f32, child: impl IntoElement) -> Sink {
    Sink {
        id: id.into(),
        level: level.clamp(0., 1.),
        child: child.into_any_element(),
    }
}

impl IntoElement for Sink {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Sink {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let height = id.and_then(|id| {
            window.with_element_state(id, |state: Option<Pixels>, _| {
                (state, state.unwrap_or(px(0.)))
            })
        });
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = height.map_or(px(0.), |height| height * self.level).into();

        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let measured = self.child.layout_as_root(
            size(
                AvailableSpace::Definite(bounds.size.width),
                AvailableSpace::MinContent,
            ),
            window,
            cx,
        );
        let changed = id.is_some_and(|id| {
            window.with_element_state(id, |state: Option<Pixels>, _| {
                (state != Some(measured.height), measured.height)
            })
        });
        if changed {
            window.request_animation_frame();
        }

        let origin = point(bounds.origin.x, bounds.bottom() - measured.height);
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
