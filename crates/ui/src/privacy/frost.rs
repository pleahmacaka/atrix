use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::{App, Global, RenderImage, Window, WindowId};
use image::imageops::{fast_blur, thumbnail};
use image::{Frame, RgbaImage};

const SHRINK: u32 = 4;

const SIGMA: f32 = 5.;

// both GDI and RenderImage keep the pixels as BGRA, so nothing swaps the channels
pub type Shot = Box<dyn FnOnce() -> Option<RgbaImage> + Send>;

pub struct Snapshot(pub fn(&Window) -> Shot);

impl Global for Snapshot {}

#[derive(Default)]
struct Frosts(HashMap<WindowId, Arc<RenderImage>>);

impl Global for Frosts {}

pub(super) fn of(window: &Window, cx: &App) -> Option<Arc<RenderImage>> {
    cx.try_global::<Frosts>()?
        .0
        .get(&window.window_handle().window_id())
        .cloned()
}

pub(super) fn shots(window: &Window, cx: &mut App) -> Vec<(WindowId, Shot)> {
    let Some(Snapshot(take)) = cx.try_global::<Snapshot>() else {
        return Vec::new();
    };
    let take = *take;
    let own = window.window_handle();
    let others = cx.windows().into_iter().filter(|handle| *handle != own);

    others
        .filter_map(|handle| {
            let shot = handle.update(cx, |_, window, _| take(window)).ok()?;

            Some((handle.window_id(), shot))
        })
        .chain([(own.window_id(), take(window))])
        .collect()
}

pub(super) fn develop(shots: Vec<(WindowId, Shot)>) -> Vec<(WindowId, RenderImage)> {
    shots
        .into_iter()
        .filter_map(|(id, shot)| Some((id, blur(&shot()?))))
        .collect()
}

fn blur(shot: &RgbaImage) -> RenderImage {
    let (width, height) = shot.dimensions();
    let small = thumbnail(shot, (width / SHRINK).max(1), (height / SHRINK).max(1));

    RenderImage::new(vec![Frame::new(fast_blur(&small, SIGMA))])
}

pub(super) fn hang(images: Vec<(WindowId, RenderImage)>, cx: &mut App) {
    let fresh = images
        .into_iter()
        .map(|(id, image)| (id, Arc::new(image)))
        .collect();
    let old = std::mem::replace(&mut cx.default_global::<Frosts>().0, fresh);

    for image in old.into_values() {
        cx.drop_image(image, None);
    }
}
