use std::hash::{DefaultHasher, Hash, Hasher};

use gpui_kit::{Hsla, PathBuilder, Pixels, Point, Window, hsla, point, px};

use super::MENTIONS;

const ARROW: f32 = 7.;

pub(super) struct Line {
    pub from: Point<Pixels>,
    pub to: Point<Pixels>,
    pub color: Hsla,
    pub dashed: bool,
    pub reach: f32,
}

impl Line {
    pub fn paint(&self, origin: Point<Pixels>, window: &mut Window) {
        let (from, to) = (origin + self.from, origin + self.to);
        let mut line = PathBuilder::stroke(px(1.5));
        if self.dashed {
            line = line.dash_array(&[px(4.), px(3.)]);
        }
        line.move_to(from);
        line.line_to(to);
        if let Ok(path) = line.build() {
            window.paint_path(path, self.color);
        }

        let (dx, dy) = (f32::from(to.x - from.x), f32::from(to.y - from.y));
        let length = (dx * dx + dy * dy).sqrt();
        if length < (self.reach + ARROW) * 2. {
            return;
        }
        let (ux, uy) = (dx / length, dy / length);
        let at = |back: f32, side: f32| {
            point(
                to.x - px(ux * back - uy * side),
                to.y - px(uy * back + ux * side),
            )
        };
        let mut head = PathBuilder::fill();
        head.move_to(at(self.reach, 0.));
        head.line_to(at(self.reach + ARROW, ARROW / 2.));
        head.line_to(at(self.reach + ARROW, -ARROW / 2.));
        head.close();
        if let Ok(path) = head.build() {
            window.paint_path(path, self.color);
        }
    }
}

pub(super) fn tint(rel: &str) -> Hsla {
    let mut hasher = DefaultHasher::new();
    rel.hash(&mut hasher);
    let hue = (hasher.finish() % 360) as f32 / 360.;

    if rel == MENTIONS {
        hsla(hue, 0.06, 0.62, 1.)
    } else {
        hsla(hue, 0.42, 0.68, 1.)
    }
}
