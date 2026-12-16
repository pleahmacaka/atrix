use gpui_kit::prelude::*;
use gpui_kit::{App, Div, Hsla, Window, div, px};

use crate::motion;
use crate::style::Palette;

const LETTERS: [[&str; 6]; 5] = [
    [
        " █████╗ ",
        "██╔══██╗",
        "███████║",
        "██╔══██║",
        "██║  ██║",
        "╚═╝  ╚═╝",
    ],
    [
        "████████╗",
        "╚══██╔══╝",
        "   ██║   ",
        "   ██║   ",
        "   ██║   ",
        "   ╚═╝   ",
    ],
    [
        "██████╗ ",
        "██╔══██╗",
        "██████╔╝",
        "██╔══██╗",
        "██║  ██║",
        "╚═╝  ╚═╝",
    ],
    ["██╗", "██║", "██║", "██║", "██║", "╚═╝"],
    [
        "██╗  ██╗",
        "╚██╗██╔╝",
        " ╚███╔╝ ",
        " ██╔██╗ ",
        "██╔╝ ██╗",
        "╚═╝  ╚═╝",
    ],
];

const BLOCK: char = '█';

#[derive(IntoElement)]
pub struct Wordmark {
    cell: f32,
}

impl Wordmark {
    pub fn new(cell: f32) -> Self {
        Self { cell }
    }
}

struct Cell {
    width: f32,
    height: f32,
    stroke: f32,
    gap: f32,
}

impl Cell {
    fn new(width: f32) -> Self {
        Self {
            width,
            height: width * 2.,
            stroke: (width * 0.16).max(1.),
            gap: width * 0.2,
        }
    }

    fn across(&self, y: f32, from: f32, to: f32) -> [f32; 4] {
        [from, y - self.stroke / 2., to - from, self.stroke]
    }

    fn down(&self, x: f32, from: f32, to: f32) -> [f32; 4] {
        [x - self.stroke / 2., from, self.stroke, to - from]
    }

    fn strokes(&self, glyph: char) -> Vec<[f32; 4]> {
        let (w, h, g, t) = (self.width, self.height, self.gap, self.stroke / 2.);
        let (x, y) = (w / 2., h / 2.);

        match glyph {
            '═' => vec![self.across(y - g, 0., w), self.across(y + g, 0., w)],
            '║' => vec![self.down(x - g, 0., h), self.down(x + g, 0., h)],
            '╗' => vec![
                self.across(y - g, 0., x + g + t),
                self.down(x + g, y - g - t, h),
                self.across(y + g, 0., x - g + t),
                self.down(x - g, y + g - t, h),
            ],
            '╔' => vec![
                self.across(y - g, x - g - t, w),
                self.down(x - g, y - g - t, h),
                self.across(y + g, x + g - t, w),
                self.down(x + g, y + g - t, h),
            ],
            '╚' => vec![
                self.down(x - g, 0., y + g + t),
                self.across(y + g, x - g - t, w),
                self.down(x + g, 0., y - g + t),
                self.across(y - g, x + g - t, w),
            ],
            '╝' => vec![
                self.down(x + g, 0., y + g + t),
                self.across(y + g, 0., x + g + t),
                self.down(x - g, 0., y - g + t),
                self.across(y - g, 0., x - g + t),
            ],
            _ => Vec::new(),
        }
    }
}

fn rows() -> Vec<Vec<char>> {
    (0..6)
        .map(|row| {
            LETTERS
                .iter()
                .flat_map(|letter| letter[row].chars())
                .collect()
        })
        .collect()
}

fn rect([x, y, w, h]: [f32; 4], color: Hsla) -> Div {
    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w))
        .h(px(h))
        .bg(color)
}

fn paint(cell: &Cell, palette: &Palette) -> (f32, Vec<Div>) {
    let rows = rows();
    let columns = rows.iter().map(Vec::len).max().unwrap_or_default();
    let mut parts = Vec::new();

    for (row, glyphs) in rows.iter().enumerate() {
        let top = row as f32 * cell.height;
        let mut column = 0;
        while column < glyphs.len() {
            let left = column as f32 * cell.width;
            let run = glyphs[column..]
                .iter()
                .take_while(|glyph| **glyph == BLOCK)
                .count();
            if run > 0 {
                let width = run as f32 * cell.width;
                parts.push(rect([left, top, width, cell.height], palette.text));
                column += run;
                continue;
            }
            parts.extend(
                cell.strokes(glyphs[column])
                    .into_iter()
                    .map(|[x, y, w, h]| rect([left + x, top + y, w, h], palette.muted)),
            );
            column += 1;
        }
    }

    (columns as f32 * cell.width, parts)
}

impl RenderOnce for Wordmark {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scale = window.scale_factor();
        let cell = Cell::new((self.cell * scale).round() / scale);
        let (width, parts) = paint(&cell, &Palette::of(cx));
        let mark = div()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(cell.height * 6.))
            .children(parts);

        if cx.reduce_motion() {
            mark.into_any_element()
        } else {
            motion::rise(mark, "compose-mark").into_any_element()
        }
    }
}
