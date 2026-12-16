use gpui_kit::component::StyledExt;
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, Rgba, Window, div, px, rgb};

use crate::motion;

const LOGO: [&str; 22] = [
    "                    -",
    "                   +@.",
    "                  +@@+",
    "                 =@@@%",
    "                -@@@@@:",
    "               :@@@@@@=",
    "              :%@@@@@@+  -:",
    "             .%@@@@@@@#  :%.",
    "            .%@@@@@@@@#  .@%.",
    "            #@@@@@@@@@#  .@@#",
    "           *@@@@@@@@@@#  .@@@*",
    "          *@@@@@@@@@@@*  :@@@@*",
    "         +@@@@@@@@@@@@+  -@@@@@+",
    "        =@@@@@@@@@@@@@-  +@@@@@@=",
    "       -@@@@@@@@@@@@@@.  #@@@@@@@-",
    "      -@@@@@@@@@@@@@@#  .@@@@@@@@@-",
    "     :%@@@@@@@@@@@@@@=  =@@@@@@@@@%:",
    "    .%@@@@@@@@@@@@@@%   %@@@@@@@@@@%.",
    "   .%@@@@@@@@@@@@@@@=  -@@@@@@@@@@@@%.",
    "  .#@@@@@@@@@@@@@@@%   %@@@@@@@@@@@@@#.",
    "  #@@@@@@@@@@@@@@@@-  =@@@@@@@@@@@@@@@#",
    " -****************+   *****************-",
];

const TONES: [u32; 2] = [0x9e6add, 0xbaa3db];

#[derive(IntoElement)]
pub struct Logo {
    cell: f32,
}

impl Logo {
    pub fn new(cell: f32) -> Self {
        Self { cell }
    }
}

struct Glyph {
    text: &'static str,
    column: usize,
    row: usize,
    tone: Rgba,
}

fn glyphs() -> impl Iterator<Item = Glyph> {
    LOGO.iter().enumerate().flat_map(|(row, line)| {
        let mut runs = 0;
        let mut previous = ' ';

        line.char_indices().filter_map(move |(column, glyph)| {
            if glyph != ' ' && previous == ' ' {
                runs += 1;
            }
            previous = glyph;

            (glyph != ' ').then(|| Glyph {
                text: &line[column..column + 1],
                column,
                row,
                tone: rgb(TONES[(runs - 1).min(TONES.len() - 1)]),
            })
        })
    })
}

fn cell(glyph: Glyph, width: f32, height: f32) -> Div {
    div()
        .absolute()
        .left(px(glyph.column as f32 * width))
        .top(px(glyph.row as f32 * height))
        .w(px(width))
        .h(px(height))
        .flex()
        .items_center()
        .justify_center()
        .text_color(glyph.tone)
        .child(glyph.text)
}

impl RenderOnce for Logo {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scale = window.scale_factor();
        let width = (self.cell * scale).round() / scale;
        let height = width * 1.9;
        let columns = LOGO.iter().map(|line| line.len()).max().unwrap_or_default();

        let mark = div()
            .relative()
            .flex_none()
            .w(px(width * columns as f32))
            .h(px(height * LOGO.len() as f32))
            .text_size(px(height * 0.78))
            .line_height(px(height))
            .font_semibold()
            .children(glyphs().map(|glyph| cell(glyph, width, height)));

        if cx.reduce_motion() {
            mark.into_any_element()
        } else {
            motion::rise(mark, "compose-mark").into_any_element()
        }
    }
}
