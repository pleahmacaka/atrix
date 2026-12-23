use std::rc::Rc;

use gpui_kit::component::ActiveTheme;
use gpui_kit::{
    App, AvailableSpace, Bounds, Element, ElementId, ElementInputHandler, Entity, FontStyle,
    FontWeight, GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, PaintQuad,
    Pixels, Point, Size, StrikethroughStyle, Style, TextAlign, TextRun, UnderlineStyle, Window,
    WrappedLine, fill, point, px, relative, size,
};

use super::Live;
use super::marks::{Display, Look};

const CARET: f32 = 1.5;

pub(super) struct Shaped {
    pub display: Display,
    pub lines: Rc<Vec<WrappedLine>>,
    pub starts: Vec<usize>,
    pub tops: Vec<Pixels>,
    pub bounds: Bounds<Pixels>,
    pub line_height: Pixels,
}

impl Shaped {
    fn line_of(&self, at: usize) -> usize {
        self.starts
            .iter()
            .rposition(|start| *start <= at)
            .unwrap_or(0)
    }

    pub fn point_for(&self, at: usize) -> Point<Pixels> {
        let line = self.line_of(at);
        let local = at - self.starts.get(line).copied().unwrap_or(0);
        let inner = (self.lines.get(line))
            .and_then(|wrapped| wrapped.position_for_index(local, self.line_height))
            .unwrap_or_default();

        point(
            self.bounds.left() + inner.x,
            self.bounds.top() + self.tops.get(line).copied().unwrap_or_default() + inner.y,
        )
    }

    pub fn index_for(&self, position: Point<Pixels>) -> usize {
        if self.lines.is_empty() {
            return 0;
        }
        let y = position.y - self.bounds.top();
        let line = (self.tops.iter()).rposition(|top| *top <= y).unwrap_or(0);
        let local = point(
            (position.x - self.bounds.left()).max(px(0.)),
            (y - self.tops[line]).max(px(0.)),
        );
        let index = match self.lines[line].closest_index_for_position(local, self.line_height) {
            Ok(index) | Err(index) => index,
        };

        self.starts[line] + index
    }
}

pub(super) struct LiveText {
    pub live: Entity<Live>,
}

pub(super) struct Prepared {
    display: Display,
    runs: Vec<TextRun>,
    font_size: Pixels,
    line_height: Pixels,
}

pub(super) struct Painted {
    lines: Rc<Vec<WrappedLine>>,
    tops: Vec<Pixels>,
    selection: Vec<PaintQuad>,
    caret: Option<PaintQuad>,
}

impl IntoElement for LiveText {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

fn runs(display: &Display, base: &gpui_kit::TextStyle, cx: &App) -> Vec<TextRun> {
    let theme = cx.theme();
    let link = theme.primary;
    let muted = theme.muted_foreground;
    let code = base.color.opacity(0.1);

    display
        .pieces
        .iter()
        .map(|piece| {
            let look: Look = piece.look;
            let mut font = base.font();
            if look.bold && font.weight < FontWeight::BOLD {
                font.weight = FontWeight::BOLD;
            }
            if look.italic {
                font.style = FontStyle::Italic;
            }
            let color: Hsla = if look.dim {
                muted
            } else if look.link || look.tag {
                link
            } else {
                base.color
            };
            let underline = (look.link && !look.dim || look.marked).then_some(UnderlineStyle {
                thickness: px(1.),
                color: Some(color),
                wavy: false,
            });

            TextRun {
                len: piece.text.len(),
                font,
                color,
                background_color: look.code.then_some(code),
                underline,
                strikethrough: look.strike.then_some(StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(color),
                }),
            }
        })
        .collect()
}

fn shape(
    text: &str,
    runs: &[TextRun],
    font_size: Pixels,
    width: Option<Pixels>,
    window: &mut Window,
) -> Vec<WrappedLine> {
    window
        .text_system()
        .shape_text(text.to_owned().into(), font_size, runs, width, None)
        .map(|lines| lines.into_vec())
        .unwrap_or_default()
}

fn tops(lines: &[WrappedLine], line_height: Pixels) -> (Vec<Pixels>, Pixels) {
    let mut tops = Vec::with_capacity(lines.len());
    let mut y = px(0.);
    for line in lines {
        tops.push(y);
        y += line.size(line_height).height.max(line_height);
    }

    (tops, y.max(line_height))
}

impl Element for LiveText {
    type RequestLayoutState = Prepared;
    type PrepaintState = Painted;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let display = self.live.read(cx).display();
        let base = window.text_style();
        let rem = window.rem_size();
        let font_size = base.font_size.to_pixels(rem);
        let line_height = base.line_height_in_pixels(rem);
        let runs = runs(&display, &base, cx);
        let (text, measured) = (display.text.clone(), runs.clone());

        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let layout = window.request_measured_layout(style, move |known, space, window, _| {
            let width = known.width.or(match space.width {
                AvailableSpace::Definite(width) => Some(width),
                _ => None,
            });
            let lines = shape(&text, &measured, font_size, width, window);
            let (_, height) = tops(&lines, line_height);

            Size {
                width: width.unwrap_or_default(),
                height,
            }
        });

        (
            layout,
            Prepared {
                display,
                runs,
                font_size,
                line_height,
            },
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        prepared: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let lines = shape(
            &prepared.display.text,
            &prepared.runs,
            prepared.font_size,
            Some(bounds.size.width),
            window,
        );
        let (tops, _) = tops(&lines, prepared.line_height);
        let mut starts = Vec::with_capacity(lines.len());
        let mut at = 0;
        for line in &lines {
            starts.push(at);
            at += line.len() + 1;
        }
        let shaped = Shaped {
            display: prepared.display.clone(),
            lines: Rc::new(lines),
            starts,
            tops,
            bounds,
            line_height: prepared.line_height,
        };

        self.live.update(cx, |live, _| {
            if let Some(at) = live.aim.take() {
                let at = shaped.display.to_source(shaped.index_for(at));
                live.buffer.move_to(at);
                window.request_animation_frame();
            }
        });

        let live = self.live.read(cx);
        let theme = cx.theme();
        let (selection_color, caret_color) = (theme.selection, window.text_style().color);
        let selected = &live.buffer.selected;
        let from = shaped.display.to_display(selected.start);
        let to = shaped.display.to_display(selected.end);
        let height = prepared.line_height;

        let (selection, caret) = if from == to {
            let at = shaped.point_for(from);
            let quad = fill(Bounds::new(at, size(px(CARET), height)), caret_color);
            (Vec::new(), Some(quad))
        } else {
            let (start, end) = (shaped.point_for(from), shaped.point_for(to));
            let rows = ((end.y - start.y) / height).round().max(0.) as usize;
            let mut quads = Vec::new();
            for row in 0..=rows {
                let y = start.y + height * row as f32;
                let left = if row == 0 { start.x } else { bounds.left() };
                let right = if row == rows { end.x } else { bounds.right() };
                if right > left {
                    quads.push(fill(
                        Bounds::from_corners(point(left, y), point(right, y + height)),
                        selection_color,
                    ));
                }
            }
            (quads, None)
        };

        let painted = Painted {
            lines: shaped.lines.clone(),
            tops: shaped.tops.clone(),
            selection,
            caret,
        };
        self.live.update(cx, |live, _| live.shaped = Some(shaped));

        painted
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        prepared: &mut Self::RequestLayoutState,
        painted: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.live.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.live.clone()),
            cx,
        );
        for quad in painted.selection.drain(..) {
            window.paint_quad(quad);
        }
        let height = prepared.line_height;
        for (line, top) in painted.lines.iter().zip(&painted.tops) {
            let origin = point(bounds.left(), bounds.top() + *top);
            let _ = line.paint_background(origin, height, TextAlign::Left, None, window, cx);
            let _ = line.paint(origin, height, TextAlign::Left, None, window, cx);
        }
        if focus.is_focused(window)
            && let Some(caret) = painted.caret.take()
        {
            window.paint_quad(caret);
        }
    }
}
