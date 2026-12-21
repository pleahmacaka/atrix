use gpui_kit::{
    Bounds, Canvas, ContentMask, Corners, Pixels, Rems, StyleRefinement, canvas, point, px, size,
};

pub fn fringe(style: StyleRefinement, radius: Rems) -> Canvas<()> {
    let shadows = style.box_shadow.unwrap_or_default();

    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let radius = radius.to_pixels(window.rem_size());
            let reach = shadows
                .iter()
                .map(|shadow| {
                    shadow.blur_radius * 3.
                        + shadow.offset.x.abs().max(shadow.offset.y.abs())
                        + shadow.spread_radius.max(px(0.))
                })
                .max()
                .unwrap_or_default()
                + px(1.);
            for band in bands(bounds, reach, radius + px(1.)) {
                window.with_content_mask(Some(ContentMask { bounds: band }), |window| {
                    window.paint_drop_shadows(bounds, Corners::all(radius), &shadows);
                });
            }
        },
    )
}

fn bands(bounds: Bounds<Pixels>, reach: Pixels, depth: Pixels) -> [Bounds<Pixels>; 4] {
    let left = bounds.left() - reach;
    let right = bounds.right() + reach;
    let wide = right - left;
    let sides = (bounds.size.height - depth * 2.).max(px(0.));

    [
        Bounds::new(point(left, bounds.top() - reach), size(wide, reach + depth)),
        Bounds::new(
            point(left, bounds.bottom() - depth),
            size(wide, depth + reach),
        ),
        Bounds::new(
            point(left, bounds.top() + depth),
            size(reach + depth, sides),
        ),
        Bounds::new(
            point(bounds.right() - depth, bounds.top() + depth),
            size(depth + reach, sides),
        ),
    ]
}
