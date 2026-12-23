use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Image, ObjectFit, RenderImage, Task, Window, div, img, rems,
};
use image::{Frame, ImageBuffer, ImageReader, Rgba, imageops};

use super::Chat;
use crate::motion;

const SIDE: f32 = 5.;

const CLOSE: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub(super) struct Picture {
    pub image: Arc<RenderImage>,
    since: Instant,
}

impl Picture {
    fn new(image: Arc<RenderImage>) -> Self {
        Self {
            image,
            since: Instant::now(),
        }
    }

    pub fn render(&self, fit: ObjectFit, window: &mut Window, cx: &App) -> AnyElement {
        let picture = img(self.image.clone()).size_full().object_fit(fit);

        motion::arrive(picture, Some(self.since), window, cx).into_any_element()
    }

    pub fn settled(&self) -> bool {
        self.since.elapsed() >= motion::ENTER
    }
}

#[derive(Default)]
pub(super) struct Pictures(RefCell<HashMap<u64, Option<Picture>>>);

impl Pictures {
    pub fn known(&self, image: &Image) -> Option<Picture> {
        self.0.borrow().get(&image.id())?.clone()
    }
}

pub(super) fn extent(image: &Image) -> Option<(u32, u32)> {
    ImageReader::new(Cursor::new(&image.bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

impl Chat {
    pub(super) fn thumb(
        &self,
        image: &Arc<Image>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = image.id();
        let known = self.pictures.0.borrow().get(&id).cloned();
        if let Some(known) = known {
            return known.map_or_else(
                || div().into_any_element(),
                |picture| picture.render(ObjectFit::Cover, window, cx),
            );
        }

        self.pictures.0.borrow_mut().insert(id, None);
        let side = f32::from(rems(SIDE).to_pixels(window.rem_size())) * window.scale_factor();
        let decoded = decode(image.clone(), Some(side), cx);
        cx.spawn(async move |this, cx| {
            let Some(image) = decoded.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let picture = Picture::new(image);
                this.pictures.0.borrow_mut().insert(id, Some(picture));
                cx.notify();
            });
        })
        .detach();

        div().into_any_element()
    }

    pub(super) fn enlarge(&self, id: usize, image: Arc<Image>, cx: &mut Context<Self>) {
        let decoded = decode(image, None, cx);
        cx.spawn(async move |this, cx| {
            let Some(image) = decoded.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(viewer) = this.viewer.as_mut().filter(|viewer| viewer.id == id) {
                    viewer.full = Some(Picture::new(image));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn shrink(&self, full: Picture, cx: &mut Context<Self>) {
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(CLOSE).await;
            cx.update(|cx| cx.drop_image(full.image, None));
        })
        .detach();
    }

    pub(super) fn forget(&mut self, cx: &mut App) {
        let full = self.viewer.take().and_then(|viewer| viewer.full);
        for picture in self.pictures.0.take().into_values().flatten().chain(full) {
            cx.drop_image(picture.image, None);
        }
    }
}

fn decode(image: Arc<Image>, side: Option<f32>, cx: &App) -> Task<Option<Arc<RenderImage>>> {
    let renderer = cx.svg_renderer();

    cx.background_executor().spawn(async move {
        let full = image
            .to_image_data(renderer)
            .inspect_err(|error| log::warn!("cannot decode an image: {error:#}"))
            .ok()?;

        Some(
            side.and_then(|side| scaled(&full, side))
                .map_or(full, Arc::new),
        )
    })
}

fn scaled(full: &RenderImage, side: f32) -> Option<RenderImage> {
    let size = full.size(0);
    let width = u32::try_from(i32::from(size.width)).ok()?;
    let height = u32::try_from(i32::from(size.height)).ok()?;
    let ratio = side / width.min(height) as f32;
    if ratio >= 1. {
        return None;
    }

    let pixels = ImageBuffer::<Rgba<u8>, _>::from_raw(width, height, full.as_bytes(0)?)?;
    let length = |length: u32| (length as f32 * ratio).ceil() as u32;
    let small = imageops::thumbnail(&pixels, length(width), length(height));

    Some(RenderImage::new(vec![Frame::new(small)]))
}
