use std::ops::Range;
use std::time::{Duration, Instant};

use unicode_segmentation::UnicodeSegmentation;

const MERGE: Duration = Duration::from_millis(800);

const DEPTH: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    text: String,
    selected: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Typing,
    Other,
}

#[derive(Default, Debug)]
pub struct Buffer {
    pub text: String,
    pub selected: Range<usize>,
    pub reversed: bool,
    pub marked: Option<Range<usize>>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last: Option<(Kind, Instant)>,
}

impl Buffer {
    pub fn reset(&mut self, text: String) {
        let end = text.len();
        self.text = text;
        self.selected = end..end;
        self.reversed = false;
        self.marked = None;
        self.undo.clear();
        self.redo.clear();
        self.last = None;
    }

    pub fn cursor(&self) -> usize {
        if self.reversed {
            self.selected.start
        } else {
            self.selected.end
        }
    }

    pub fn anchor(&self) -> usize {
        if self.reversed {
            self.selected.end
        } else {
            self.selected.start
        }
    }

    pub fn clamp(&self, offset: usize) -> usize {
        let mut offset = offset.min(self.text.len());
        while !self.text.is_char_boundary(offset) {
            offset -= 1;
        }

        offset
    }

    pub fn move_to(&mut self, offset: usize) {
        let offset = self.clamp(offset);
        self.selected = offset..offset;
        self.reversed = false;
    }

    pub fn select_to(&mut self, offset: usize) {
        let offset = self.clamp(offset);
        let anchor = self.anchor();
        if offset < anchor {
            self.selected = offset..anchor;
            self.reversed = true;
        } else {
            self.selected = anchor..offset;
            self.reversed = false;
        }
    }

    pub fn select(&mut self, range: Range<usize>) {
        let (start, end) = (self.clamp(range.start), self.clamp(range.end));
        self.selected = start.min(end)..start.max(end);
        self.reversed = end < start;
    }

    pub fn previous(&self, offset: usize) -> usize {
        (self.text.grapheme_indices(true).rev())
            .find_map(|(index, _)| (index < offset).then_some(index))
            .unwrap_or(0)
    }

    pub fn next(&self, offset: usize) -> usize {
        (self.text.grapheme_indices(true))
            .find_map(|(index, _)| (index > offset).then_some(index))
            .unwrap_or(self.text.len())
    }

    pub fn word_start(&self, offset: usize) -> usize {
        (self.text.unicode_word_indices().rev())
            .find_map(|(index, _)| (index < offset).then_some(index))
            .unwrap_or(0)
    }

    pub fn word_end(&self, offset: usize) -> usize {
        (self.text.unicode_word_indices())
            .map(|(index, word)| index + word.len())
            .find(|end| *end > offset)
            .unwrap_or(self.text.len())
    }

    pub fn word_at(&self, offset: usize) -> Range<usize> {
        (self.text.split_word_bound_indices())
            .map(|(index, word)| index..index + word.len())
            .find(|range| range.contains(&offset) || range.end == offset)
            .unwrap_or(offset..offset)
    }

    pub fn line_start(&self, offset: usize) -> usize {
        self.text[..self.clamp(offset)]
            .rfind('\n')
            .map_or(0, |at| at + 1)
    }

    pub fn line_end(&self, offset: usize) -> usize {
        let offset = self.clamp(offset);
        self.text[offset..]
            .find('\n')
            .map_or(self.text.len(), |at| offset + at)
    }

    fn remember(&mut self, kind: Kind) {
        let now = Instant::now();
        let merge = kind == Kind::Typing
            && self
                .last
                .is_some_and(|(last, at)| last == Kind::Typing && now - at < MERGE);
        if !merge {
            self.undo.push(Snapshot {
                text: self.text.clone(),
                selected: self.selected.clone(),
            });
            if self.undo.len() > DEPTH {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last = Some((kind, now));
    }

    pub fn replace(&mut self, range: Option<Range<usize>>, text: &str) {
        let range = self.target(range);
        let kind = if range.is_empty() && !text.contains('\n') && self.marked.is_none() {
            Kind::Typing
        } else {
            Kind::Other
        };
        if self.marked.is_none() {
            self.remember(kind);
        }
        self.text.replace_range(range.clone(), text);
        let end = range.start + text.len();
        self.selected = end..end;
        self.reversed = false;
        self.marked = None;
    }

    pub fn replace_and_mark(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
    ) {
        let range = self.target(range);
        if self.marked.is_none() {
            self.remember(if range.is_empty() {
                Kind::Typing
            } else {
                Kind::Other
            });
        }
        self.text.replace_range(range.clone(), text);
        self.marked = (!text.is_empty()).then(|| range.start..range.start + text.len());
        let inserted = text.encode_utf16().count();
        let base = self.utf16_offset(range.start);
        self.selected = match selected {
            Some(inner) => {
                let start = self.utf8_offset(base + inner.start.min(inserted));
                let end = self.utf8_offset(base + inner.end.min(inserted));
                start..end
            }
            None => {
                let end = range.start + text.len();
                end..end
            }
        };
        self.reversed = false;
    }

    pub fn unmark(&mut self) {
        self.marked = None;
        self.last = None;
    }

    fn target(&self, range: Option<Range<usize>>) -> Range<usize> {
        let range = range
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selected.clone());

        self.clamp(range.start)..self.clamp(range.end)
    }

    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        self.redo.push(Snapshot {
            text: std::mem::replace(&mut self.text, previous.text),
            selected: self.selected.clone(),
        });
        self.selected = previous.selected;
        self.reversed = false;
        self.marked = None;
        self.last = None;

        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(Snapshot {
            text: std::mem::replace(&mut self.text, next.text),
            selected: self.selected.clone(),
        });
        self.selected = next.selected;
        self.reversed = false;
        self.marked = None;
        self.last = None;

        true
    }

    pub fn utf16_offset(&self, offset: usize) -> usize {
        self.text[..self.clamp(offset)].encode_utf16().count()
    }

    pub fn utf8_offset(&self, offset: usize) -> usize {
        let mut counted = 0;
        for (index, c) in self.text.char_indices() {
            if counted >= offset {
                return index;
            }
            counted += c.len_utf16();
        }

        self.text.len()
    }

    pub fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.utf16_offset(range.start)..self.utf16_offset(range.end)
    }

    pub fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.utf8_offset(range.start)..self.utf8_offset(range.end)
    }
}
