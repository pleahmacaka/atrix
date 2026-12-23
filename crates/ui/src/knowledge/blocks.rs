use std::ops::Range;

use markdown::mdast::Node;

const PARAGRAPH: &str = "\n\n";

pub(super) const ITEM: &str = "\n";

#[derive(Clone, PartialEq)]
pub(super) struct Block {
    pub id: u64,
    pub text: String,
    pub gap: String,
}

#[derive(Default)]
pub(super) struct Body {
    lead: String,
    tail: String,
    pub blocks: Vec<Block>,
    next: u64,
}

impl Body {
    pub fn parse(text: &str) -> Self {
        let mut body = Self::default();
        body.adopt(text);

        body
    }

    pub fn adopt(&mut self, text: &str) {
        let (lead, parts, tail) = split(text);
        let mut old: Vec<_> = (std::mem::take(&mut self.blocks).into_iter())
            .map(Some)
            .collect();
        let mut kept: Vec<Option<u64>> = (parts.iter())
            .map(|(text, _)| {
                let same = |block: &Option<Block>| {
                    (block.as_ref()).is_some_and(|block| block.text == *text)
                };
                let at = old.iter().position(same)?;

                old[at].take().map(|block| block.id)
            })
            .collect();
        for (id, block) in kept.iter_mut().zip(&mut old) {
            if id.is_none() {
                *id = block.take().map(|block| block.id);
            }
        }
        let mut blocks = Vec::with_capacity(parts.len());

        for ((text, gap), id) in parts.into_iter().zip(kept) {
            let id = id.unwrap_or_else(|| self.fresh());
            blocks.push(Block { id, text, gap });
        }

        self.lead = lead;
        self.tail = tail;
        self.blocks = blocks;
        self.ensure();
    }

    pub fn ensure(&mut self) {
        if self.blocks.is_empty() {
            let id = self.fresh();
            self.blocks.push(Block {
                id,
                text: String::new(),
                gap: String::new(),
            });
        }
    }

    pub fn fresh(&mut self) -> u64 {
        self.next += 1;

        self.next
    }

    pub fn index(&self, id: u64) -> Option<usize> {
        self.blocks.iter().position(|block| block.id == id)
    }

    pub fn text(&self) -> String {
        let kept: Vec<&Block> = self
            .blocks
            .iter()
            .filter(|block| !block.text.trim().is_empty())
            .collect();
        let mut out = self.lead.clone();

        for (index, block) in kept.iter().enumerate() {
            out.push_str(&block.text);
            if index + 1 < kept.len() {
                out.push_str(if block.gap.is_empty() {
                    PARAGRAPH
                } else {
                    &block.gap
                });
            }
        }
        out.push_str(&self.tail);

        out
    }

    pub fn insert_after(&mut self, index: usize, text: String, gap: &str) -> u64 {
        let id = self.fresh();
        let moved = std::mem::replace(&mut self.blocks[index].gap, gap.to_owned());
        self.blocks.insert(
            index + 1,
            Block {
                id,
                text,
                gap: moved,
            },
        );

        id
    }

    pub fn merge_up(&mut self, index: usize) -> Option<(u64, usize)> {
        if index == 0 || index >= self.blocks.len() {
            return None;
        }
        let removed = self.blocks.remove(index);
        let previous = &mut self.blocks[index - 1];
        let at = previous.text.len();
        previous.text.push_str(&removed.text);
        previous.gap = removed.gap;

        Some((previous.id, at))
    }
}

fn split(text: &str) -> (String, Vec<(String, String)>, String) {
    let spans = spans(text);
    let (Some(first), Some(last)) = (spans.first(), spans.last()) else {
        return (text.to_owned(), Vec::new(), String::new());
    };
    let lead = text[..first.start].to_owned();
    let tail = text[last.end..].to_owned();
    let parts = spans
        .iter()
        .enumerate()
        .map(|(index, span)| {
            let gap = spans
                .get(index + 1)
                .map_or("", |next| &text[span.end..next.start]);
            (text[span.clone()].to_owned(), gap.to_owned())
        })
        .collect();

    (lead, parts, tail)
}

fn spans(text: &str) -> Vec<Range<usize>> {
    let whole = || {
        if text.trim().is_empty() {
            Vec::new()
        } else {
            std::iter::once(0..text.len()).collect()
        }
    };
    let Ok(root) = markdown::to_mdast(text, &markdown::ParseOptions::gfm()) else {
        return whole();
    };
    let span = |node: &Node| {
        let at = node.position()?;
        let end = text.get(at.start.offset..at.end.offset)?.trim_end().len();

        Some(at.start.offset..at.start.offset + end)
    };
    let mut spans = Vec::new();

    for node in root.children().map(Vec::as_slice).unwrap_or_default() {
        match node {
            Node::List(list) => spans.extend(list.children.iter().filter_map(span)),
            node => spans.extend(span(node)),
        }
    }

    let sound = spans.iter().all(|span| {
        span.start <= span.end
            && span.end <= text.len()
            && text.is_char_boundary(span.start)
            && text.is_char_boundary(span.end)
    }) && spans.windows(2).all(|pair| pair[0].end <= pair[1].start);

    if sound { spans } else { whole() }
}

pub(super) fn heading(text: &str) -> Option<usize> {
    let level = text.chars().take_while(|c| *c == '#').count();
    let spaced = text[level..].is_empty() || text[level..].starts_with(' ');

    ((1..=6).contains(&level) && spaced).then_some(level)
}

pub(super) fn fence(text: &str) -> bool {
    let text = text.trim_start();

    text.starts_with("```") || text.starts_with("~~~")
}

pub(super) fn marker(text: &str) -> Option<(usize, String)> {
    let indent = text.len() - text.trim_start_matches(' ').len();
    let (pad, rest) = text.split_at(indent);

    for bullet in ["- ", "* ", "+ "] {
        if let Some(after) = rest.strip_prefix(bullet) {
            let task = ["[ ] ", "[x] ", "[X] "]
                .iter()
                .any(|task| after.starts_with(task));
            return Some(if task {
                (indent + bullet.len() + 4, format!("{pad}{bullet}[ ] "))
            } else {
                (indent + bullet.len(), format!("{pad}{bullet}"))
            });
        }
    }

    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let delimiter = rest[digits..].chars().next()?;
    let spaced = rest[digits + delimiter.len_utf8()..].starts_with(' ');
    if !(1..10).contains(&digits) || !matches!(delimiter, '.' | ')') || !spaced {
        return None;
    }
    let number: u64 = rest[..digits].parse().ok()?;

    Some((
        indent + digits + 2,
        format!("{pad}{}{delimiter} ", number + 1),
    ))
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Lead {
    Heading(usize),
    Bullet(usize),
    Task(usize, bool),
    Ordered(usize, String),
    Quote,
}

pub(super) fn lead(text: &str) -> Option<(usize, Lead)> {
    if let Some(level) = heading(text)
        && text.len() > level
    {
        return Some((level + 1, Lead::Heading(level)));
    }
    if text.starts_with("> ") {
        return Some((2, Lead::Quote));
    }
    let indent = text.len() - text.trim_start_matches(' ').len();
    let rest = &text[indent..];
    let depth = indent / 2;

    for bullet in ["- ", "* ", "+ "] {
        let Some(after) = rest.strip_prefix(bullet) else {
            continue;
        };
        let at = indent + bullet.len();
        for (task, done) in [("[ ] ", false), ("[x] ", true), ("[X] ", true)] {
            if after.starts_with(task) {
                return Some((at + task.len(), Lead::Task(depth, done)));
            }
        }
        return Some((at, Lead::Bullet(depth)));
    }

    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let delimiter = rest[digits..].chars().next()?;
    let label = &rest[..digits + delimiter.len_utf8()];
    let spaced = rest[label.len()..].starts_with(' ');
    if !(1..10).contains(&digits) || !matches!(delimiter, '.' | ')') || !spaced {
        return None;
    }

    Some((
        indent + label.len() + 1,
        Lead::Ordered(depth, label.to_owned()),
    ))
}
