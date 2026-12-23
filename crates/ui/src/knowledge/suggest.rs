use gpui_kit::component::{ActiveTheme, ThemeStyled, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, SharedString, Window, div, px};

use atrix_client::replica::top;

use super::Knowledge;
use super::page::Page;
use super::store::Doc;
use crate::motion;
use crate::style::Palette;

const SHOWN: usize = 6;

#[derive(Clone, PartialEq)]
pub(super) struct Suggest {
    pub start: usize,
    pub query: String,
    pub selected: usize,
}

pub(super) fn score(title: &str, query: &str) -> Option<(u8, usize)> {
    let title = title.to_lowercase();
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some((3, title.len()));
    }
    if title.starts_with(&query) {
        return Some((0, title.len()));
    }
    if title.contains(&query) {
        return Some((1, title.len()));
    }

    let mut wanted = query.chars().peekable();
    let mut gaps = 0;
    for c in title.chars() {
        match wanted.peek() {
            Some(next) if *next == c => {
                wanted.next();
            }
            Some(_) => gaps += 1,
            None => break,
        }
    }

    wanted.peek().is_none().then_some((2, gaps))
}

impl Knowledge {
    fn found(&self, query: &str) -> Vec<(String, String, Option<String>)> {
        let own = self.current().map(|doc| doc.id.clone());
        let here = self
            .current()
            .map(|doc| top(&doc.key).to_owned())
            .unwrap_or_default();
        let away = |doc: &Doc| top(&doc.key) != here;
        let mut found: Vec<_> = (self.vault.docs.iter())
            .filter(|doc| Some(&doc.id) != own.as_ref())
            .filter_map(|doc| Some((score(&doc.title, query)?, doc)))
            .collect();
        found.sort_by(|a, b| {
            (away(a.1), a.0)
                .cmp(&(away(b.1), b.0))
                .then_with(|| a.1.title.cmp(&b.1.title))
        });

        found
            .into_iter()
            .take(SHOWN)
            .map(|(_, doc)| {
                let vault = away(doc).then(|| top(&doc.key).to_owned());
                (doc.id.clone(), doc.title.clone(), vault)
            })
            .collect()
    }

    pub(super) fn suggest_update(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.page.as_mut() else {
            return;
        };
        let editor = page.editor.read(cx);
        let text = editor.value().to_string();
        let mut cursor = editor.cursor().min(text.len());
        while !text.is_char_boundary(cursor) {
            cursor -= 1;
        }
        let before = &text[..cursor];
        let fresh = before.rfind("[[").and_then(|start| {
            let query = &before[start + 2..];
            let open = !query.contains("]]") && !query.contains('\n') && !query.starts_with("kg_");
            open.then(|| Suggest {
                start,
                query: query.to_owned(),
                selected: 0,
            })
        });
        let kept = match (&page.suggest, fresh) {
            (Some(old), Some(fresh)) if old.start == fresh.start && old.query == fresh.query => {
                Some(old.clone())
            }
            (_, fresh) => fresh,
        };
        if page.suggest != kept {
            page.suggest = kept;
            cx.notify();
        }
    }

    pub(super) fn suggest_move(&mut self, down: bool, cx: &mut Context<Self>) -> bool {
        let Some(query) = (self.page.as_ref())
            .and_then(|page| page.suggest.as_ref())
            .map(|suggest| suggest.query.clone())
        else {
            return false;
        };
        let count = self.found(&query).len();
        let Some(suggest) = self.page.as_mut().and_then(|page| page.suggest.as_mut()) else {
            return false;
        };
        if count == 0 {
            return false;
        }
        suggest.selected = if down {
            (suggest.selected + 1) % count
        } else {
            (suggest.selected + count - 1) % count
        };
        cx.notify();

        true
    }

    pub(super) fn suggest_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(suggest) = self.page.as_ref().and_then(|page| page.suggest.clone()) else {
            return false;
        };
        let Some((id, _, _)) = self.found(&suggest.query).into_iter().nth(suggest.selected) else {
            return false;
        };
        self.accept(id, window, cx);

        true
    }

    pub(super) fn suggest_close(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = (self.page.as_mut()).is_some_and(|page| page.suggest.take().is_some());
        if closed {
            cx.notify();
        }

        closed
    }

    fn accept(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.page.as_mut() else {
            return;
        };
        let Some(suggest) = page.suggest.take() else {
            return;
        };
        let editor = page.editor.clone();
        let text = editor.read(cx).value().to_string();
        let end = (suggest.start + 2 + suggest.query.len()).min(text.len());
        let link = format!("[[{id}]]");
        let caret = suggest.start + link.len();
        let Some(rest) = text.get(end..) else {
            return;
        };
        let value = format!("{}{link}{rest}", &text[..suggest.start]);

        editor.update(cx, |editor, cx| {
            editor.set_value(value, window, cx);
            editor.set_selected_range(caret..caret, cx);
            editor.focus(window, cx);
        });
        self.touch(cx);
        cx.notify();
    }

    pub(super) fn render_suggest(
        &self,
        page: &Page,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let found = page
            .suggest
            .as_ref()
            .map(|suggest| (suggest.selected, self.found(&suggest.query)))
            .filter(|(_, found)| !found.is_empty());
        let shown = motion::presence(
            SharedString::from(format!("kg-suggest/{}", page.key)),
            found.is_some().then_some(()),
            window,
            cx,
        );
        let (selected, found) = found.unwrap_or_default();
        let rows = motion::presence_list(
            SharedString::from(format!("kg-suggest-rows/{}", page.key)),
            found
                .into_iter()
                .enumerate()
                .map(|(index, row)| (row.0.clone(), (index, row)))
                .collect(),
            window,
            cx,
        );
        let hover = palette.selected;

        motion::band(shown, |_| {
            v_flex()
                .mt_1()
                .w(px(280.))
                .p_1()
                .gap_0p5()
                .popover_style(cx)
                .text_sm()
                .text_color(cx.theme().popover_foreground)
                .children(rows.iter().map(|phase| {
                    let (index, (id, title, vault)) = phase.value.clone();
                    let muted = cx.theme().muted_foreground;
                    let row =
                        h_flex()
                            .id(SharedString::from(format!("kg-suggest/{id}")))
                            .h_8()
                            .px_2()
                            .relative()
                            .rounded_md()
                            .cursor_pointer()
                            .child(motion::highlight(
                                SharedString::from(format!("kg-suggest-on/{id}")),
                                index == selected,
                                hover,
                            ))
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(SharedString::from(title)),
                            )
                            .children(vault.map(|vault| {
                                div().relative().text_xs().text_color(muted).child(vault)
                            }))
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.accept(id.clone(), window, cx);
                                }),
                            );
                    motion::row(phase, row)
                }))
                .into_any_element()
        })
    }
}
