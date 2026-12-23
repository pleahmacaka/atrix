use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, CursorStyle, Image, MouseButton, MouseDownEvent, MouseMoveEvent,
    ObjectFit, Pixels, Point, ScrollEvent, Size, Window, anchored, deferred, div, point, px, size,
};

use super::Chat;
use super::pictures::{self, Picture};
use crate::motion;

const FILL: f32 = 0.9;

const ZOOM: (f32, f32) = (0.1, 20.);

const WHEEL: f32 = 240.;

#[derive(Clone)]
pub struct Viewer {
    pub(super) id: usize,
    pub(super) full: Option<Picture>,
    thumb: Option<Picture>,
    natural: Option<(u32, u32)>,
    scale: f32,
    offset: Point<Pixels>,
    grab: Option<Point<Pixels>>,
}

impl Chat {
    pub(super) fn view(&mut self, id: usize, image: Arc<Image>, cx: &mut Context<Self>) {
        self.close_view(cx);
        let thumb = self.pictures.known(&image);
        let natural = pictures::extent(&image);
        self.enlarge(id, image, cx);
        self.viewer = Some(Viewer {
            id,
            full: None,
            thumb,
            natural,
            scale: 1.,
            offset: Point::default(),
            grab: None,
        });
        cx.notify();
    }

    pub(super) fn close_view(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(viewer) = self.viewer.take() else {
            return false;
        };
        if let Some(full) = viewer.full {
            self.shrink(full, cx);
        }
        cx.notify();

        true
    }

    fn zoom(&mut self, event: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };

        let delta = event.delta.pixel_delta(window.line_height()).y;
        let scale = (viewer.scale * (f32::from(delta) / WHEEL).exp()).clamp(ZOOM.0, ZOOM.1);
        let viewport = window.viewport_size();
        let cursor = event.position - point(viewport.width / 2., viewport.height / 2.);
        let ratio = scale / viewer.scale;
        viewer.offset = cursor - (cursor - viewer.offset) * ratio;
        viewer.scale = scale;
        cx.notify();
    }

    fn grab(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if let Some(viewer) = self.viewer.as_mut() {
            viewer.grab = Some(event.position - viewer.offset);
        }
        cx.stop_propagation();
    }

    fn pan(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        let Some(grab) = viewer.grab else {
            return;
        };

        if event.pressed_button == Some(MouseButton::Left) {
            viewer.offset = event.position - grab;
        } else {
            viewer.grab = None;
        }
        cx.notify();
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        if let Some(viewer) = self.viewer.as_mut() {
            viewer.grab = None;
        }
        cx.notify();
    }

    pub(super) fn render_viewer(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let current = self
            .viewer
            .as_ref()
            .map(|viewer| (viewer.id, viewer.clone()));

        motion::presence_by("viewer", current, window, cx)
            .into_iter()
            .map(|phase| {
                let viewer = &phase.value;
                let viewport = window.viewport_size();
                let shown = fitted(viewer, viewport, window);

                let origin = point(
                    viewport.width / 2. + viewer.offset.x - shown.width / 2.,
                    viewport.height / 2. + viewer.offset.y - shown.height / 2.,
                );

                let picture = div()
                    .id(("viewer-image", viewer.id))
                    .absolute()
                    .left(origin.x)
                    .top(origin.y)
                    .w(shown.width)
                    .h(shown.height)
                    .cursor(if viewer.grab.is_some() {
                        CursorStyle::ClosedHand
                    } else {
                        CursorStyle::OpenHand
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event, _, cx| this.grab(event, cx)),
                    )
                    .children(viewer.pictures().map(|picture| {
                        let picture = picture.render(ObjectFit::Contain, window, cx);
                        div().absolute().inset_0().child(picture)
                    }));

                let layer = div()
                    .id(("viewer", viewer.id))
                    .relative()
                    .w(viewport.width)
                    .h(viewport.height)
                    .overflow_hidden()
                    .opacity(phase.level)
                    .bg(gpui_kit::black().opacity(0.78))
                    .occlude()
                    .when(!phase.leaving, |layer| {
                        layer
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.close_view(cx);
                                }),
                            )
                            .on_scroll(
                                cx.listener(|this, event, window, cx| this.zoom(event, window, cx)),
                            )
                            .on_mouse_move(cx.listener(|this, event, _, cx| this.pan(event, cx)))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.release(cx)),
                            )
                    })
                    .child(picture);

                deferred(anchored().position(point(px(0.), px(0.))).child(layer))
                    .with_priority(2)
                    .into_any_element()
            })
            .collect()
    }
}

impl Viewer {
    fn pictures(&self) -> impl Iterator<Item = &Picture> {
        let covered = self.full.as_ref().is_some_and(Picture::settled);

        (self.thumb.iter().filter(move |_| !covered)).chain(&self.full)
    }

    fn natural(&self) -> Option<(u32, u32)> {
        let full = self.full.as_ref().map(|full| full.image.size(0));

        full.map_or(self.natural, |full| {
            let width = u32::try_from(i32::from(full.width)).ok()?;
            Some((width, u32::try_from(i32::from(full.height)).ok()?))
        })
    }
}

fn fitted(viewer: &Viewer, viewport: Size<Pixels>, window: &Window) -> Size<Pixels> {
    let natural = viewer
        .natural()
        .map(|(width, height)| {
            let ratio = window.scale_factor();
            size(px(width as f32 / ratio), px(height as f32 / ratio))
        })
        .filter(|natural| natural.width > px(0.) && natural.height > px(0.))
        .unwrap_or_else(|| {
            let side = viewport.width.min(viewport.height);
            size(side, side)
        });

    let fit = (viewport.width * FILL / natural.width)
        .min(viewport.height * FILL / natural.height)
        .min(1.);

    size(
        natural.width * fit * viewer.scale,
        natural.height * fit * viewer.scale,
    )
}
