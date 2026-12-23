use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, ElementId, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Size, Style, Window, point, px, relative, size,
};

pub(super) type Extent = Rc<Cell<Size<Pixels>>>;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Pin {
    Top,
    Bottom,
    Left,
}

pub(super) struct Reveal {
    pub extent: Extent,
    pub base: Size<Pixels>,
    pub level: f32,
    pub pin: Pin,
    pub child: AnyElement,
}

pub(super) fn between(base: Size<Pixels>, extent: Size<Pixels>, level: f32) -> Size<Pixels> {
    size(
        base.width + (extent.width - base.width) * level,
        base.height + (extent.height - base.height) * level,
    )
}

impl Reveal {
    fn settled(&self) -> bool {
        self.level >= 1.
    }
}

impl IntoElement for Reveal {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Reveal {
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
        if self.settled() {
            return (self.child.request_layout(window, cx), ());
        }

        let shown = between(self.base, self.extent.get(), self.level);
        let mut style = Style::default();
        style.size.height = shown.height.max(px(0.)).into();
        if self.pin == Pin::Left {
            style.size.width = shown.width.max(px(0.)).into();
        } else {
            style.size.width = relative(1.).into();
            style.min_size.height = style.size.height;
        }

        (window.request_layout(style, None, cx), ())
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
        if self.settled() {
            self.extent.set(bounds.size);
            self.child.prepaint(window, cx);
            return;
        }

        let width = if self.pin == Pin::Left {
            AvailableSpace::MaxContent
        } else {
            AvailableSpace::Definite(bounds.size.width)
        };
        let measured =
            self.child
                .layout_as_root(size(width, AvailableSpace::MinContent), window, cx);
        self.extent.set(measured);

        let origin = match self.pin {
            Pin::Top | Pin::Left => bounds.origin,
            Pin::Bottom => point(bounds.origin.x, bounds.bottom() - measured.height),
        };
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
        if self.settled() {
            self.child.paint(window, cx);
            return;
        }

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            self.child.paint(window, cx);
        });
    }
}
