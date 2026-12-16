use std::ops::Range;

use markdown::mdast::Node;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: bool,
    pub tag: bool,
    pub dim: bool,
    pub marked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Style {
    Bold,
    Italic,
    Strike,
    Code,
    Link,
    Wiki {
        target: String,
        alias: Option<String>,
    },
    Tag,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub whole: Range<usize>,
    pub inner: Range<usize>,
    pub style: Style,
}

impl Span {
    fn marks(&self) -> [Range<usize>; 2] {
        [
            self.whole.start..self.inner.start,
            self.inner.end..self.whole.end,
        ]
    }

    pub fn touches(&self, offset: usize) -> bool {
        self.whole.start <= offset && offset <= self.whole.end
    }

    fn apply(&self, look: &mut Look) {
        match self.style {
            Style::Bold => look.bold = true,
            Style::Italic => look.italic = true,
            Style::Strike => look.strike = true,
            Style::Code => look.code = true,
            Style::Link | Style::Wiki { .. } => look.link = true,
            Style::Tag => look.tag = true,
        }
    }
}

pub fn spans(text: &str) -> Vec<Span> {
    let mut found = Vec::new();
    if let Ok(root) = markdown::to_mdast(text, &markdown::ParseOptions::gfm()) {
        walk(&root, text, &mut found);
    }
    found.retain(|span| {
        span.whole.start <= span.inner.start
            && span.inner.start <= span.inner.end
            && span.inner.end <= span.whole.end
            && span.whole.end <= text.len()
            && [
                span.whole.start,
                span.inner.start,
                span.inner.end,
                span.whole.end,
            ]
            .iter()
            .all(|at| text.is_char_boundary(*at))
    });
    found.sort_by_key(|span| (span.whole.start, std::cmp::Reverse(span.whole.end)));

    found
}

fn range(node: &Node) -> Option<Range<usize>> {
    let at = node.position()?;

    Some(at.start.offset..at.end.offset)
}

fn inside(children: &[Node]) -> Option<Range<usize>> {
    let first = range(children.first()?)?;
    let last = range(children.last()?)?;

    Some(first.start..last.end)
}

fn walk(node: &Node, text: &str, found: &mut Vec<Span>) {
    let styled = match node {
        Node::Strong(_) => Some(Style::Bold),
        Node::Emphasis(_) => Some(Style::Italic),
        Node::Delete(_) => Some(Style::Strike),
        Node::Link(_) => Some(Style::Link),
        _ => None,
    };
    match node {
        Node::InlineCode(_) => {
            if let Some(whole) = range(node) {
                let source = &text[whole.clone()];
                let ticks = source.len() - source.trim_start_matches('`').len();
                if whole.len() >= ticks * 2 {
                    found.push(Span {
                        inner: whole.start + ticks..whole.end - ticks,
                        whole,
                        style: Style::Code,
                    });
                }
            }
        }
        Node::Text(_) => {
            if let Some(whole) = range(node) {
                scan(text, whole, found);
            }
        }
        _ => {}
    }
    if let (Some(style), Some(whole)) = (styled, range(node)) {
        let inner = node
            .children()
            .and_then(|children| inside(children))
            .unwrap_or_else(|| whole.clone());
        found.push(Span {
            whole,
            inner,
            style,
        });
    }
    for child in node.children().map(Vec::as_slice).unwrap_or_default() {
        walk(child, text, found);
    }
}

fn scan(text: &str, within: Range<usize>, found: &mut Vec<Span>) {
    let Some(slice) = text.get(within.clone()) else {
        return;
    };
    let base = within.start;
    let mut at = 0;

    while at < slice.len() {
        let rest = &slice[at..];
        if let Some(after) = rest.strip_prefix("[[")
            && let Some(end) = after.find("]]").filter(|end| !after[..*end].contains('\n'))
            && end > 0
        {
            let inner = &after[..end];
            let (target, alias) = match inner.split_once('|') {
                Some((target, alias)) => (target, Some(alias.trim().to_owned())),
                None => (inner, None),
            };
            let start = base + at;
            found.push(Span {
                whole: start..start + end + 4,
                inner: start + 2..start + 2 + end,
                style: Style::Wiki {
                    target: target.trim().to_owned(),
                    alias: alias.filter(|alias| !alias.is_empty()),
                },
            });
            at += end + 4;
            continue;
        }
        let opens = rest.starts_with('#')
            && slice[..at]
                .chars()
                .next_back()
                .is_none_or(char::is_whitespace);
        if opens {
            let name = rest[1..]
                .char_indices()
                .find(|(_, c)| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '/')))
                .map_or(rest.len() - 1, |(index, _)| index);
            if name > 0 {
                let start = base + at;
                found.push(Span {
                    whole: start..start + 1 + name,
                    inner: start..start + 1 + name,
                    style: Style::Tag,
                });
                at += 1 + name;
                continue;
            }
        }
        at += rest.chars().next().map_or(1, char::len_utf8);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub start: usize,
    pub source: Range<usize>,
    pub text: String,
    pub look: Look,
    pub atomic: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Display {
    pub text: String,
    pub pieces: Vec<Piece>,
}

pub fn active(span: &Span, selected: &Range<usize>, marked: Option<&Range<usize>>) -> bool {
    span.touches(selected.start)
        || span.touches(selected.end)
        || marked
            .is_some_and(|marked| marked.start <= span.whole.end && span.whole.start <= marked.end)
}

pub fn display(
    text: &str,
    spans: &[Span],
    selected: &Range<usize>,
    marked: Option<&Range<usize>>,
    label: &dyn Fn(&str) -> Option<String>,
) -> Display {
    let live: Vec<bool> = (spans.iter())
        .map(|span| active(span, selected, marked))
        .collect();
    let mut hidden = Vec::new();
    let mut dimmed = Vec::new();
    let mut replaced = Vec::new();
    for (span, live) in spans.iter().zip(&live) {
        match (&span.style, live) {
            (Style::Tag, _) => {}
            (Style::Wiki { target, alias }, false) => {
                let shown = (alias.clone())
                    .or_else(|| label(target))
                    .unwrap_or_else(|| target.clone());
                replaced.push((span.whole.clone(), shown));
            }
            (_, false) => hidden.extend(span.marks()),
            (_, true) => dimmed.extend(span.marks()),
        }
    }

    let mut cuts = vec![0, text.len()];
    for span in spans {
        cuts.extend([
            span.whole.start,
            span.whole.end,
            span.inner.start,
            span.inner.end,
        ]);
    }
    if let Some(marked) = marked {
        cuts.extend([marked.start, marked.end]);
    }
    cuts.retain(|cut| *cut <= text.len() && text.is_char_boundary(*cut));
    cuts.sort_unstable();
    cuts.dedup();

    let covers = |outer: &Range<usize>, a: usize, b: usize| outer.start <= a && b <= outer.end;
    let look_of = |a: usize, b: usize| {
        let mut look = Look::default();
        for span in spans.iter().filter(|span| covers(&span.inner, a, b)) {
            span.apply(&mut look);
        }
        look.dim = dimmed.iter().any(|mark| mark.start < b && a < mark.end);
        look.marked = marked.is_some_and(|marked| covers(marked, a, b) && a < b);
        look
    };

    let mut shown = Display::default();
    for pair in cuts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if let Some((whole, label)) = replaced.iter().find(|(whole, _)| covers(whole, a, b)) {
            if whole.start == a {
                let mut look = look_of(whole.start, whole.end);
                look.link = true;
                push(&mut shown, whole.clone(), label, look, true);
            }
            continue;
        }
        if hidden.iter().any(|mark| covers(mark, a, b)) {
            continue;
        }
        push(&mut shown, a..b, &text[a..b], look_of(a, b), false);
    }

    shown
}

fn push(shown: &mut Display, source: Range<usize>, text: &str, look: Look, atomic: bool) {
    if text.is_empty() && !atomic {
        return;
    }
    if let Some(last) = shown.pieces.last_mut()
        && !atomic
        && !last.atomic
        && last.look == look
        && last.source.end == source.start
    {
        last.source.end = source.end;
        last.text.push_str(text);
        shown.text.push_str(text);
        return;
    }
    shown.pieces.push(Piece {
        start: shown.text.len(),
        source,
        text: text.to_owned(),
        look,
        atomic,
    });
    shown.text.push_str(text);
}

impl Display {
    pub fn to_display(&self, offset: usize) -> usize {
        for piece in &self.pieces {
            if offset < piece.source.start {
                return piece.start;
            }
            if offset <= piece.source.end {
                return match (piece.atomic, offset == piece.source.start) {
                    (true, true) => piece.start,
                    (true, false) => piece.start + piece.text.len(),
                    (false, _) => piece.start + (offset - piece.source.start),
                };
            }
        }

        self.text.len()
    }

    pub fn to_source(&self, at: usize) -> usize {
        for (index, piece) in self.pieces.iter().enumerate() {
            let end = piece.start + piece.text.len();
            if at > end {
                continue;
            }
            if at == end
                && piece.look == Look::default()
                && let Some(next) = self.pieces.get(index + 1)
            {
                return next.source.start;
            }
            return match (piece.atomic, at == piece.start) {
                (true, true) => piece.source.start,
                (true, false) => piece.source.end,
                (false, _) => piece.source.start + (at - piece.start).min(piece.source.len()),
            };
        }

        self.pieces.last().map_or(0, |piece| piece.source.end)
    }
}
