use std::cmp::Ordering;
use std::collections::BTreeMap;

use atrix_client::replica::top;
use gpui_kit::component::input::{Enter, InputState, MoveDown, MoveUp};
use gpui_kit::component::{ActiveTheme, ThemeStyled, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Entity, SharedString, Window, anchored, deferred, div, px};

use super::Knowledge;
use super::store::Doc;
use super::suggest::score;
use crate::motion;
use crate::style::Palette;

const SHOWN: usize = 8;

#[derive(Default)]
pub(super) struct Query {
    tags: Vec<String>,
    vaults: Vec<String>,
    words: Vec<String>,
}

fn tokens(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut current = String::new();
    let mut quoted = false;

    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !current.is_empty() {
                    found.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        found.push(current);
    }

    found
}

impl Query {
    pub fn parse(text: &str) -> Self {
        let mut query = Self::default();
        for token in tokens(text) {
            let lower = token.to_lowercase();
            if let Some(tag) = lower.strip_prefix('#').filter(|tag| !tag.is_empty()) {
                query.tags.push(tag.to_owned());
            } else if let Some(vault) = lower.strip_prefix("vault:").filter(|v| !v.is_empty()) {
                query.vaults.push(vault.to_owned());
            } else {
                query.words.push(lower);
            }
        }

        query
    }

    pub fn is_empty(&self) -> bool {
        self.tags.is_empty() && self.vaults.is_empty() && self.words.is_empty()
    }

    pub fn matches(&self, doc: &Doc) -> bool {
        let tagged =
            (self.tags.iter()).all(|tag| doc.tags.iter().any(|own| own.to_lowercase() == *tag));
        let vault = top(&doc.key).to_lowercase();
        let placed = self.vaults.is_empty() || self.vaults.contains(&vault);
        let found = self.words.is_empty() || {
            let title = doc.title.to_lowercase();
            let body = doc.body.to_lowercase();
            (self.words.iter()).all(|word| title.contains(word) || body.contains(word))
        };

        tagged && placed && found
    }
}

pub(super) fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let number = |chars: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(c) = chars.peek().copied().filter(char::is_ascii_digit) {
                        digits.push(c);
                        chars.next();
                    }
                    digits.trim_start_matches('0').to_owned()
                };
                let (left, right) = (number(&mut a), number(&mut b));
                let order = left.len().cmp(&right.len()).then_with(|| left.cmp(&right));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Hint {
    insert: String,
    label: String,
    count: Option<usize>,
}

impl Knowledge {
    fn hints(&self, text: &str) -> Vec<Hint> {
        if text.ends_with(char::is_whitespace) {
            return Vec::new();
        }
        let last = tokens(text).pop().unwrap_or_default();

        let mut found: Vec<((u8, usize), Hint)> = if let Some(typed) = last.strip_prefix('#') {
            let mut counts: BTreeMap<String, usize> = BTreeMap::new();
            for tag in self.vault.docs.iter().flat_map(|doc| doc.tags.iter()) {
                *counts.entry(tag.clone()).or_default() += 1;
            }
            counts
                .into_iter()
                .filter_map(|(tag, count)| {
                    let rank = score(&tag, typed)?;
                    Some((
                        rank,
                        Hint {
                            insert: format!("#{tag} "),
                            label: format!("#{tag}"),
                            count: Some(count),
                        },
                    ))
                })
                .collect()
        } else if let Some(typed) = last.strip_prefix("vault:") {
            (self.vault.vaults.iter())
                .filter_map(|vault| {
                    let rank = score(&vault.name, typed)?;
                    let name = if vault.name.contains(' ') {
                        format!("\"{}\"", vault.name)
                    } else {
                        vault.name.clone()
                    };
                    Some((
                        rank,
                        Hint {
                            insert: format!("vault:{name} "),
                            label: vault.name.clone(),
                            count: None,
                        },
                    ))
                })
                .collect()
        } else {
            Vec::new()
        };
        found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| natural(&a.1.label, &b.1.label)));

        found
            .into_iter()
            .take(SHOWN)
            .map(|(_, hint)| hint)
            .collect()
    }

    fn pick_hint(
        &mut self,
        search: &Entity<InputState>,
        hint: &Hint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = search.read(cx).value().to_string();
        let start = text.rfind(char::is_whitespace).map_or(0, |at| {
            at + text[at..].chars().next().map_or(1, char::len_utf8)
        });
        let value = format!("{}{}", &text[..start], hint.insert);
        let caret = value.len();
        self.hint = 0;
        search.update(cx, |input, cx| {
            input.set_value(value, window, cx);
            input.set_selected_range(caret..caret, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn step_hint(
        &mut self,
        search: &Entity<InputState>,
        down: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let count = self.hints(&search.read(cx).value()).len();
        if count == 0 {
            return false;
        }
        self.hint = if down {
            (self.hint + 1) % count
        } else {
            (self.hint + count - 1) % count
        };
        cx.notify();

        true
    }

    pub(super) fn render_search(
        &mut self,
        search: &Entity<InputState>,
        field: impl IntoElement,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let hints = self.hints(&search.read(cx).value());
        let selected = self.hint.min(hints.len().saturating_sub(1));
        let shown = motion::presence(
            "kg-search-hints",
            (!hints.is_empty()).then_some(()),
            window,
            cx,
        );
        let rows = motion::presence_list(
            "kg-search-hint-rows",
            (hints.iter().cloned().enumerate())
                .map(|(index, hint)| (hint.label.clone(), (index, hint)))
                .collect(),
            window,
            cx,
        );
        let (up, down, enter) = (search.clone(), search.clone(), search.clone());
        let picker = search.clone();
        let picked = hints.clone();
        let muted = palette.muted;
        let lit = palette.selected;

        let list = motion::band(shown, |_| {
            v_flex()
                .mt_1()
                .w(px(240.))
                .p_1()
                .gap_0p5()
                .popover_style(cx)
                .text_sm()
                .text_color(cx.theme().popover_foreground)
                .children(rows.iter().map(|phase| {
                    let (index, hint) = phase.value.clone();
                    let search = picker.clone();
                    let row = h_flex()
                        .id(SharedString::from(format!("kg-hint/{}", hint.label)))
                        .h_8()
                        .px_2()
                        .gap_2()
                        .relative()
                        .rounded_md()
                        .cursor_pointer()
                        .child(motion::highlight(
                            SharedString::from(format!("kg-hint-on/{}", hint.label)),
                            index == selected,
                            lit,
                        ))
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(hint.label.clone()),
                        )
                        .children(hint.count.map(|count| {
                            div()
                                .relative()
                                .text_xs()
                                .text_color(muted)
                                .child(count.to_string())
                        }))
                        .on_mouse_down(
                            gpui_kit::MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.pick_hint(&search, &hint, window, cx);
                            }),
                        );
                    motion::row(phase, row)
                }))
                .into_any_element()
        });

        div()
            .relative()
            .capture_action(cx.listener(move |this, _: &MoveUp, _, cx| {
                if this.step_hint(&up, false, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |this, _: &MoveDown, _, cx| {
                if this.step_hint(&down, true, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |this, _: &Enter, window, cx| {
                if let Some(hint) = picked.get(this.hint.min(picked.len().saturating_sub(1))) {
                    cx.stop_propagation();
                    this.pick_hint(&enter, hint, window, cx);
                }
            }))
            .child(field)
            .child(
                div()
                    .absolute()
                    .top_full()
                    .left_0()
                    .child(deferred(anchored().child(list)).with_priority(1)),
            )
    }
}

impl Knowledge {
    pub(super) fn resolve(&self, target: &str, here: &str) -> Option<(String, String)> {
        if target.starts_with("kg_") {
            let doc = self.doc(target);
            return Some((
                target.to_owned(),
                doc.map_or_else(|| target.to_owned(), |doc| doc.title.clone()),
            ));
        }
        let path = target.strip_suffix(".md").unwrap_or(target).to_lowercase();
        let stem = |doc: &Doc| {
            doc.key
                .strip_suffix(".md")
                .unwrap_or(&doc.key)
                .to_lowercase()
        };
        let named = |doc: &Doc| {
            doc.title.to_lowercase() == path
                || stem(doc)
                    .rsplit('/')
                    .next()
                    .is_some_and(|name| name == path)
        };
        let local = format!("{}/{path}", here.to_lowercase());
        let docs = &self.vault.docs;

        (docs.iter().find(|doc| stem(doc) == path))
            .or_else(|| docs.iter().find(|doc| stem(doc) == local))
            .or_else(|| docs.iter().find(|doc| top(&doc.key) == here && named(doc)))
            .or_else(|| docs.iter().find(|doc| named(doc)))
            .map(|doc| (doc.id.clone(), doc.title.clone()))
    }
}
