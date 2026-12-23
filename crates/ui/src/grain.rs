use std::sync::{Arc, OnceLock};

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, Corners, Pixels, RenderImage, Window, canvas, div, point, px, size,
};
use image::{Frame, Rgba, RgbaImage};

const TILE: u32 = 256;

pub fn grain(opacity: f32) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .opacity(opacity)
        .child(canvas(|_, _, _| (), |bounds, (), window, _| cover(bounds, window)).size_full())
        .into_any_element()
}

fn cover(bounds: Bounds<Pixels>, window: &mut Window) {
    let side = TILE as f32 / window.scale_factor();
    let columns = (f32::from(bounds.size.width) / side).ceil() as usize;
    let rows = (f32::from(bounds.size.height) / side).ceil() as usize;

    for row in 0..rows {
        for column in 0..columns {
            let offset = point(px(column as f32 * side), px(row as f32 * side));
            let tile = Bounds::new(bounds.origin + offset, size(px(side), px(side)));
            let painted = window.paint_image(tile, tile, Corners::default(), texture(), 0, false);
            if let Err(error) = painted {
                log::warn!("grain: {error:#}");
                return;
            }
        }
    }
}

fn texture() -> Arc<RenderImage> {
    static TEXTURE: OnceLock<Arc<RenderImage>> = OnceLock::new();

    TEXTURE
        .get_or_init(|| {
            let mut seed = 0x9e37_79b9_u32;
            let mut next = || {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed >> 24
            };
            let pixels = RgbaImage::from_fn(TILE, TILE, |_, _| {
                let shade = (70 + (next() + next() + next()) * 5 / 24) as u8;
                Rgba([shade, shade, shade, 164])
            });

            Arc::new(RenderImage::new(vec![Frame::new(pixels)]))
        })
        .clone()
}
