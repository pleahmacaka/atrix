use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::input::{
    Backspace, Enter, InputEvent, InputState, MoveDown, MoveUp, TextareaState,
};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Subscription, Window};

use super::Knowledge;
use super::blocks::{self, Body, ITEM};
use super::store::{self, Actor, Doc, Edit, Link};
use crate::menu;

const AUTOSAVE: Duration = Duration::from_millis(600);

pub(super) const SAVED_FOR: Duration = Duration::from_millis(1400);

const RELATED: &str = "related";

const PARAGRAPH: &str = "\n\n";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Stamp {
    Created,
    Updated,
}

pub(super) struct Page {
    pub key: String,
    pub title: Entity<InputState>,
    pub description: Entity<InputState>,
    pub scope: Entity<InputState>,
    pub tag: Entity<InputState>,
    pub find: Entity<InputState>,
    pub stamp: Entity<InputState>,
    pub editor: Entity<TextareaState>,
    pub dating: Option<Stamp>,
    pub tags: Vec<String>,
    pub links: Vec<Link>,
    pub body: Body,
    pub active: Option<u64>,
    pub saved: Option<Instant>,
    pub reveal: Rc<Cell<bool>>,
    edits: u64,
    _subscriptions: Vec<Subscription>,
}

impl Page {
    fn new(doc: &Doc, window: &mut Window, cx: &mut Context<Knowledge>) -> Self {
        let field = |placeholder: &'static str,
                     value: &str,
                     window: &mut Window,
                     cx: &mut Context<Knowledge>| {
            let value = value.to_owned();
            cx.new(|cx| menu::field(placeholder, window, cx).default_value(value))
        };
        let title = field("Untitled", &doc.title, window, cx);
        let description = field("Empty", &doc.description, window, cx);
        let scope = field("network", &doc.scope, window, cx);
        let tag = field("", "", window, cx);
        let find = field("", "", window, cx);
        let stamp = field("", "", window, cx);
        let editor = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 400));

        let subscriptions = vec![
            cx.subscribe_in(&title, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.touch(cx),
                InputEvent::PressEnter { .. } => this.enter_body(window, cx),
                InputEvent::Blur => this.title_left(window, cx),
                InputEvent::Focus => {}
            }),
            cx.subscribe_in(&description, window, field_events),
            cx.subscribe_in(&scope, window, field_events),
            cx.subscribe_in(&tag, window, |this, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } | InputEvent::Blur = event {
                    this.add_tags(window, cx);
                }
            }),
            cx.subscribe_in(&find, window, |_, _, event, _, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&stamp, window, |this, _, event, _, cx| {
                if let InputEvent::PressEnter { .. } | InputEvent::Blur = event {
                    this.commit_stamp(cx);
                }
            }),
            cx.subscribe_in(&editor, window, |this, _, event, _, cx| match event {
                InputEvent::Change => this.touch(cx),
                InputEvent::Blur => this.commit(cx),
                InputEvent::PressEnter { .. } | InputEvent::Focus => {}
            }),
        ];

        Self {
            key: doc.key.clone(),
            title,
            description,
            scope,
            tag,
            find,
            stamp,
            editor,
            dating: None,
            tags: doc.tags.clone(),
            links: doc.links.clone(),
            body: Body::parse(&doc.body),
            active: None,
            saved: None,
            reveal: Rc::default(),
            edits: 0,
            _subscriptions: subscriptions,
        }
    }

    fn settle(&mut self, cx: &mut Context<Knowledge>) {
        let Some(index) = self.active.and_then(|id| self.body.index(id)) else {
            return;
        };

        self.body.blocks[index].text = self.editor.read(cx).value().to_string();
    }

    fn collect(&mut self, doc: &Doc, cx: &mut Context<Knowledge>) -> Edit {
        self.settle(cx);
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
        let scope = text(&self.scope);
        let title = text(&self.title);

        Edit {
            title: if title.is_empty() {
                doc.title.clone()
            } else {
                title
            },
            description: text(&self.description),
            tags: self.tags.clone(),
            scope: if scope.is_empty() {
                "network".to_owned()
            } else {
                scope
            },
            links: self.links.clone(),
            created: doc.created.clone(),
            updated: doc.updated.clone(),
            body: self.body.text(),
        }
    }
}

fn field_events(
    this: &mut Knowledge,
    _: &Entity<InputState>,
    event: &InputEvent,
    _: &mut Window,
    cx: &mut Context<Knowledge>,
) {
    match event {
        InputEvent::Change => this.touch(cx),
        InputEvent::PressEnter { .. } | InputEvent::Blur => this.flush(cx),
        InputEvent::Focus => {}
    }
}

impl Knowledge {
    pub(super) fn ensure_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.current().cloned() else {
            self.page = None;
            return;
        };
        if self.page.as_ref().is_some_and(|page| page.key == doc.key) {
            return;
        }

        self.page = Some(Page::new(&doc, window, cx));
    }

    pub(super) fn actor(&self) -> Actor {
        Actor::Human {
            name: self.user.clone(),
            device: self.device.clone(),
        }
    }

    fn touch(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.page.as_mut() else {
            return;
        };
        page.edits += 1;
        let edits = page.edits;

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE).await;
            let _ = this.update(cx, |this, cx| {
                if this.page.as_ref().is_some_and(|page| page.edits == edits) {
                    this.flush(cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn flush(&mut self, cx: &mut Context<Self>) {
        self.save_with(|_| {}, cx);
    }

    fn save_with(&mut self, adjust: impl FnOnce(&mut Edit), cx: &mut Context<Self>) {
        let (Some(root), Some(doc)) = (self.root.clone(), self.current().cloned()) else {
            return;
        };
        let actor = self.actor();
        let Some(page) = self.page.as_mut().filter(|page| page.key == doc.key) else {
            return;
        };
        let mut edit = page.collect(&doc, cx);
        adjust(&mut edit);
        if edit == doc.edit() {
            return;
        }

        match store::save(&root, &doc, edit, &actor) {
            Ok(saved) => {
                self.note = None;
                if let Some(page) = self.page.as_mut() {
                    page.saved = Some(Instant::now());
                }
                self.replace(saved, cx);
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SAVED_FOR).await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(page) = this.page.as_mut()
                            && page.saved.is_some_and(|at| at.elapsed() >= SAVED_FOR)
                        {
                            page.saved = None;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            Err(error) => {
                self.note = Some(format!("{error:#}").into());
                cx.notify();
            }
        }
    }

    fn title_left(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(title) = self.current().map(|doc| doc.title.clone()) else {
            return;
        };
        if let Some(page) = self.page.as_ref()
            && page.title.read(cx).value().trim().is_empty()
        {
            page.title
                .update(cx, |input, cx| input.set_value(title, window, cx));
        }
        self.flush(cx);
    }

    fn enter_body(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = self
            .page
            .as_ref()
            .and_then(|page| page.body.blocks.first())
            .map(|block| block.id);
        if let Some(id) = first {
            self.activate(id, Some(0), window, cx);
        }
    }

    pub(super) fn commit(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.page.as_mut().filter(|page| page.active.is_some()) else {
            return;
        };
        page.settle(cx);
        page.active = None;
        let text = page.body.text();
        page.body.adopt(&text);
        self.flush(cx);
        cx.notify();
    }

    pub(super) fn activate(
        &mut self,
        id: u64,
        at: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = self.page.as_mut() else {
            return;
        };
        page.settle(cx);
        let Some(index) = page.body.index(id) else {
            return;
        };
        let text = page.body.blocks[index].text.clone();
        let mut offset = at.unwrap_or(text.len()).min(text.len());
        while !text.is_char_boundary(offset) {
            offset -= 1;
        }
        page.active = Some(id);
        page.reveal.set(true);
        page.editor.update(cx, |editor, cx| {
            editor.set_value(text, window, cx);
            editor.set_selected_range(offset..offset, cx);
            editor.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn append_block(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.page.as_mut() else {
            return;
        };
        page.settle(cx);
        let Some(last) = page.body.blocks.len().checked_sub(1) else {
            return;
        };
        let block = &page.body.blocks[last];
        let id = if block.text.trim().is_empty() {
            block.id
        } else {
            page.active = None;
            page.body.insert_after(last, String::new(), PARAGRAPH)
        };

        self.activate(id, Some(0), window, cx);
    }

    fn caret(&self, cx: &Context<Self>) -> Option<(usize, String, usize, bool)> {
        let page = self.page.as_ref()?;
        let index = page.body.index(page.active?)?;
        let editor = page.editor.read(cx);
        let selected = !editor.selected_range().is_empty();

        Some((index, editor.value().to_string(), editor.cursor(), selected))
    }

    pub(super) fn split_block(
        &mut self,
        action: &Enter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((index, text, cursor, _)) = self.caret(cx) else {
            return;
        };
        if action.shift || action.secondary || blocks::fence(&text) {
            return;
        }
        cx.stop_propagation();
        let Some(page) = self.page.as_mut() else {
            return;
        };
        let (before, after) = text.split_at(cursor.min(text.len()));
        page.active = None;

        match blocks::marker(&text) {
            Some((len, _)) if text.get(len..).is_none_or(|rest| rest.trim().is_empty()) => {
                let id = page.body.blocks[index].id;
                page.body.blocks[index].text = String::new();
                if index > 0 {
                    page.body.blocks[index - 1].gap = PARAGRAPH.to_owned();
                }
                self.activate(id, Some(0), window, cx);
            }
            Some((_, next)) => {
                let caret = next.len();
                let fresh = format!("{next}{}", after.trim_start());
                page.body.blocks[index].text = before.trim_end().to_owned();
                let id = page.body.insert_after(index, fresh, ITEM);
                self.activate(id, Some(caret), window, cx);
            }
            None => {
                let fresh = after.trim_start().to_owned();
                page.body.blocks[index].text = before.trim_end().to_owned();
                let id = page.body.insert_after(index, fresh, PARAGRAPH);
                self.activate(id, Some(0), window, cx);
            }
        }
        self.touch(cx);
    }

    pub(super) fn join_block(
        &mut self,
        _: &Backspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((index, _, cursor, selected)) = self.caret(cx) else {
            return;
        };
        if selected || cursor != 0 || index == 0 {
            return;
        }
        cx.stop_propagation();
        let Some(page) = self.page.as_mut() else {
            return;
        };
        page.settle(cx);
        page.active = None;
        if let Some((id, at)) = page.body.merge_up(index) {
            self.activate(id, Some(at), window, cx);
            self.touch(cx);
        }
    }

    pub(super) fn step_up(&mut self, _: &MoveUp, window: &mut Window, cx: &mut Context<Self>) {
        self.step(false, window, cx);
    }

    pub(super) fn step_down(&mut self, _: &MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        self.step(true, window, cx);
    }

    fn step(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((index, _, cursor, selected)) = self.caret(cx) else {
            return;
        };
        if selected {
            return;
        }

        cx.defer_in(window, move |this, window, cx| {
            let Some((now, _, moved, _)) = this.caret(cx) else {
                return;
            };
            if now != index || moved != cursor {
                return;
            }
            let target = this.page.as_ref().and_then(|page| {
                let at = if down {
                    index + 1
                } else {
                    index.checked_sub(1)?
                };
                page.body.blocks.get(at).map(|block| block.id)
            });
            if let Some(id) = target {
                this.activate(id, down.then_some(0), window, cx);
            }
        });
    }

    fn add_tags(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.page.as_mut() else {
            return;
        };
        let typed = page.tag.read(cx).value().to_string();
        let fresh: Vec<String> = typed
            .split(',')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned)
            .collect();
        if fresh.is_empty() {
            return;
        }

        for tag in fresh {
            if !page.tags.contains(&tag) {
                page.tags.push(tag);
            }
        }
        page.tag
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.flush(cx);
        cx.notify();
    }

    pub(super) fn remove_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        if let Some(page) = self.page.as_mut() {
            page.tags.retain(|known| known != tag);
            self.flush(cx);
            cx.notify();
        }
    }

    pub(super) fn add_link(&mut self, to: String, cx: &mut Context<Self>) {
        if let Some(page) = self.page.as_mut() {
            page.links.push(Link {
                to,
                rel: RELATED.to_owned(),
            });
            self.flush(cx);
            cx.notify();
        }
    }

    pub(super) fn remove_link(&mut self, link: &Link, cx: &mut Context<Self>) {
        if let Some(page) = self.page.as_mut() {
            page.links.retain(|known| known != link);
            self.flush(cx);
            cx.notify();
        }
    }

    pub(super) fn edit_stamp(&mut self, stamp: Stamp, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.current() else {
            return;
        };
        let value = match stamp {
            Stamp::Created => doc.created.clone(),
            Stamp::Updated => doc.updated.clone(),
        };
        let Some(page) = self.page.as_mut() else {
            return;
        };
        page.dating = Some(stamp);
        page.stamp.update(cx, |input, cx| {
            input.set_value(value, window, cx);
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    fn commit_stamp(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.page.as_mut() else {
            return;
        };
        let Some(stamp) = page.dating.take() else {
            return;
        };
        let value = page.stamp.read(cx).value().trim().to_owned();

        self.save_with(
            move |edit| match stamp {
                Stamp::Created => edit.created = value,
                Stamp::Updated => edit.updated = value,
            },
            cx,
        );
        cx.notify();
    }
}
