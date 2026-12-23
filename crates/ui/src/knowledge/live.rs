mod buffer;
mod element;
mod marks;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::base::actions::{SelectDown, SelectLeft, SelectRight, SelectUp};
use gpui_kit::component::input::{
    Backspace, Copy, Cut, Delete, DeleteToBeginningOfLine, DeleteToEndOfLine, DeleteToNextWordEnd,
    DeleteToPreviousWordStart, Enter, InputEvent, MoveDown, MoveEnd, MoveHome, MoveLeft, MoveRight,
    MoveToEnd, MoveToNextWord, MoveToPreviousWord, MoveToStart, MoveUp, Paste, Redo, SelectAll,
    SelectToEnd, SelectToEndOfLine, SelectToNextWordEnd, SelectToPreviousWordStart, SelectToStart,
    SelectToStartOfLine, ShowCharacterPalette, Undo,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, ClipboardItem, Context, CursorStyle, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    SharedString, Subscription, UTF16Selection, Window, div, point,
};

use buffer::Buffer;
use element::{LiveText, Shaped};
use marks::{Display, Span};

pub struct Live {
    buffer: Buffer,
    focus: FocusHandle,
    shaped: Option<Shaped>,
    labels: BTreeMap<String, String>,
    selecting: bool,
    aim: Option<Point<Pixels>>,
    parsed: RefCell<(String, Rc<Vec<Span>>)>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<InputEvent> for Live {}

impl Focusable for Live {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Live {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus(&focus, window, |_, _, cx| cx.emit(InputEvent::Focus)),
            cx.on_blur(&focus, window, |this, _, cx| {
                this.selecting = false;
                this.buffer.unmark();
                cx.emit(InputEvent::Blur);
                cx.notify();
            }),
        ];

        Live {
            buffer: Buffer::default(),
            focus,
            shaped: None,
            labels: BTreeMap::new(),
            selecting: false,
            aim: None,
            parsed: RefCell::default(),
            _subscriptions: subscriptions,
        }
    }

    pub fn value(&self) -> SharedString {
        SharedString::from(self.buffer.text.clone())
    }

    pub fn cursor(&self) -> usize {
        self.buffer.cursor()
    }

    pub fn selected_range(&self) -> Range<usize> {
        self.buffer.selected.clone()
    }

    pub fn set_value(
        &mut self,
        text: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.buffer.reset(text.into().to_string());
        self.aim = None;
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    pub fn set_selected_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.buffer.select(range);
        cx.notify();
    }

    pub fn aim(&mut self, at: Point<Pixels>) {
        self.aim = Some(at);
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    pub fn set_labels(&mut self, labels: BTreeMap<String, String>) {
        self.labels = labels;
    }

    fn spans(&self) -> Rc<Vec<Span>> {
        let mut parsed = self.parsed.borrow_mut();
        if parsed.0 != self.buffer.text {
            let spans = marks::spans(&self.buffer.text);
            *parsed = (self.buffer.text.clone(), Rc::new(spans));
        }

        parsed.1.clone()
    }

    pub fn wiki_targets(&self) -> Vec<String> {
        self.spans()
            .iter()
            .filter_map(|span| match &span.style {
                marks::Style::Wiki { target, .. } => Some(target.clone()),
                _ => None,
            })
            .collect()
    }

    fn display(&self) -> Display {
        let spans = self.spans();
        let labels = &self.labels;

        marks::display(
            &self.buffer.text,
            &spans,
            &self.buffer.selected,
            self.buffer.marked.as_ref(),
            &|target| labels.get(target).cloned(),
        )
    }

    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.notify_text_input_changed(&self.focus);
        cx.emit(InputEvent::Change);
        cx.notify();
    }

    fn moved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    fn go(&mut self, offset: usize, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        if extend {
            self.buffer.select_to(offset);
        } else {
            self.buffer.move_to(offset);
        }
        self.moved(window, cx);
    }

    fn erase(&mut self, target: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.selected.is_empty() {
            let cursor = self.buffer.cursor();
            if target == cursor {
                return;
            }
            self.buffer.select(cursor.min(target)..cursor.max(target));
        }
        self.buffer.replace(None, "");
        self.changed(window, cx);
    }

    fn vertical(&self, down: bool) -> Option<usize> {
        let shaped = self.shaped.as_ref()?;
        let at = shaped.display.to_display(self.buffer.cursor());
        let here = shaped.point_for(at);
        let height = shaped.line_height;
        let y = if down {
            here.y + height
        } else {
            here.y - height
        };
        if y < shaped.bounds.top() || y >= shaped.bounds.bottom() {
            return None;
        }
        let found = shaped.index_for(point(here.x, y + height / 2.));

        Some(shaped.display.to_source(found))
    }

    fn index_at(&self, position: Point<Pixels>) -> usize {
        self.shaped
            .as_ref()
            .map_or(self.buffer.text.len(), |shaped| {
                shaped.display.to_source(shaped.index_for(position))
            })
    }

    fn left(&mut self, _: &MoveLeft, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.buffer.selected.clone();
        let target = if selected.is_empty() {
            self.buffer.previous(selected.start)
        } else {
            selected.start
        };
        self.go(target, false, window, cx);
    }

    fn right(&mut self, _: &MoveRight, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.buffer.selected.clone();
        let target = if selected.is_empty() {
            self.buffer.next(selected.end)
        } else {
            selected.end
        };
        self.go(target, false, window, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.buffer.previous(self.buffer.cursor());
        self.go(target, true, window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.buffer.next(self.buffer.cursor());
        self.go(target, true, window, cx);
    }

    fn up(&mut self, _: &MoveUp, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.vertical(false) {
            self.go(target, false, window, cx);
        }
    }

    fn down(&mut self, _: &MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.vertical(true) {
            self.go(target, false, window, cx);
        }
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.vertical(false).unwrap_or(0);
        self.go(target, true, window, cx);
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.vertical(true).unwrap_or(self.buffer.text.len());
        self.go(target, true, window, cx);
    }

    fn home(&mut self, _: &MoveHome, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.buffer.line_start(self.buffer.cursor());
        self.go(target, false, window, cx);
    }

    fn end(&mut self, _: &MoveEnd, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.buffer.line_end(self.buffer.cursor());
        self.go(target, false, window, cx);
    }

    fn select_home(
        &mut self,
        _: &SelectToStartOfLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.buffer.line_start(self.buffer.cursor());
        self.go(target, true, window, cx);
    }

    fn select_end(&mut self, _: &SelectToEndOfLine, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.buffer.line_end(self.buffer.cursor());
        self.go(target, true, window, cx);
    }

    fn start(&mut self, _: &MoveToStart, window: &mut Window, cx: &mut Context<Self>) {
        self.go(0, false, window, cx);
    }

    fn finish(&mut self, _: &MoveToEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.go(self.buffer.text.len(), false, window, cx);
    }

    fn select_start(&mut self, _: &SelectToStart, window: &mut Window, cx: &mut Context<Self>) {
        self.go(0, true, window, cx);
    }

    fn select_finish(&mut self, _: &SelectToEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.go(self.buffer.text.len(), true, window, cx);
    }

    fn word_left(&mut self, _: &MoveToPreviousWord, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.buffer.word_start(self.buffer.cursor());
        self.go(target, false, window, cx);
    }

    fn word_right(&mut self, _: &MoveToNextWord, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.buffer.word_end(self.buffer.cursor());
        self.go(target, false, window, cx);
    }

    fn select_word_left(
        &mut self,
        _: &SelectToPreviousWordStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.buffer.word_start(self.buffer.cursor());
        self.go(target, true, window, cx);
    }

    fn select_word_right(
        &mut self,
        _: &SelectToNextWordEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.buffer.word_end(self.buffer.cursor());
        self.go(target, true, window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.buffer.previous(self.buffer.cursor());
        self.erase(target, window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.buffer.next(self.buffer.cursor());
        self.erase(target, window, cx);
    }

    fn delete_word_left(
        &mut self,
        _: &DeleteToPreviousWordStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.buffer.word_start(self.buffer.cursor());
        self.erase(target, window, cx);
    }

    fn delete_word_right(
        &mut self,
        _: &DeleteToNextWordEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.buffer.word_end(self.buffer.cursor());
        self.erase(target, window, cx);
    }

    fn delete_home(
        &mut self,
        _: &DeleteToBeginningOfLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.buffer.line_start(self.buffer.cursor());
        self.erase(target, window, cx);
    }

    fn delete_end(&mut self, _: &DeleteToEndOfLine, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.buffer.line_end(self.buffer.cursor());
        self.erase(target, window, cx);
    }

    fn enter(&mut self, action: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.replace(None, "\n");
        self.changed(window, cx);
        cx.emit(InputEvent::PressEnter {
            secondary: action.secondary,
            shift: action.shift,
        });
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.select(0..self.buffer.text.len());
        self.moved(window, cx);
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let selected = self.buffer.selected.clone();
        if !selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.buffer.text[selected].to_owned(),
            ));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.buffer.selected.clone();
        if selected.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(
            self.buffer.text[selected].to_owned(),
        ));
        self.buffer.replace(None, "");
        self.changed(window, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.buffer.replace(None, &text.replace("\r\n", "\n"));
            self.changed(window, cx);
        }
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.undo() {
            self.changed(window, cx);
        }
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.redo() {
            self.changed(window, cx);
        }
    }

    fn palette(&mut self, _: &ShowCharacterPalette, window: &mut Window, _: &mut Context<Self>) {
        window.show_character_palette();
    }

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        window.request_virtual_keyboard();
        let at = self.index_at(event.position);
        match event.click_count {
            2 => {
                let word = self.buffer.word_at(at);
                self.buffer.select(word);
                self.moved(window, cx);
            }
            count if count >= 3 => {
                self.buffer.select(0..self.buffer.text.len());
                self.moved(window, cx);
            }
            _ => {
                self.selecting = true;
                self.go(at, event.modifiers.shift, window, cx);
            }
        }
    }

    fn drag(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.selecting && event.pressed_button == Some(MouseButton::Left) {
            let at = self.index_at(event.position);
            self.go(at, true, window, cx);
        }
    }

    fn release(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }

    fn display_bounds(
        &self,
        range: Range<usize>,
        element: Bounds<Pixels>,
    ) -> Option<Bounds<Pixels>> {
        let shaped = self.shaped.as_ref()?;
        let start = shaped.point_for(shaped.display.to_display(range.start));
        let end = shaped.point_for(shaped.display.to_display(range.end));
        let end = if end.y > start.y { start } else { end };
        let height = shaped.line_height;
        let shift = element.origin - shaped.bounds.origin;

        Some(Bounds::from_corners(
            start + shift,
            point(end.x.max(start.x + gpui_kit::px(1.)), start.y + height) + shift,
        ))
    }
}

impl EntityInputHandler for Live {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.buffer.range_from_utf16(&range);
        adjusted.replace(self.buffer.range_to_utf16(&range));

        self.buffer.text.get(range).map(str::to_owned)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.buffer.range_to_utf16(&self.buffer.selected),
            reversed: self.buffer.reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.buffer.range_from_utf16(&range);
        self.buffer.select(range);
        self.moved(window, cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.buffer.utf16_offset(self.buffer.text.len()))
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (self.buffer.marked.as_ref()).map(|marked| self.buffer.range_to_utf16(marked))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.unmark();
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // soft keyboards send Enter as typed "\n", which must split the block like the key does
        if range.is_none() && self.buffer.marked.is_none() && is_line_break(text) {
            window.dispatch_action(
                Box::new(Enter {
                    secondary: false,
                    shift: false,
                }),
                cx,
            );
            return;
        }
        let range = range.map(|range| self.buffer.range_from_utf16(&range));
        self.buffer.replace(range, text);
        self.changed(window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.buffer.range_from_utf16(&range));
        self.buffer.replace_and_mark(range, text, selected);
        self.changed(window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        element: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.buffer.range_from_utf16(&range);

        self.display_bounds(range, element)
    }

    fn selection_bounds_for_range(
        &mut self,
        range: Range<usize>,
        element: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range, element, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let shaped = self.shaped.as_ref()?;
        let at = shaped.display.to_source(shaped.index_for(position));

        Some(self.buffer.utf16_offset(at))
    }
}

fn is_line_break(text: &str) -> bool {
    matches!(text, "\n" | "\r" | "\r\n")
}

impl Render for Live {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("kg-live")
            .key_context("Input")
            .track_focus(&self.focus)
            .w_full()
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::start))
            .on_action(cx.listener(Self::finish))
            .on_action(cx.listener(Self::select_start))
            .on_action(cx.listener(Self::select_finish))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::delete_home))
            .on_action(cx.listener(Self::delete_end))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::palette))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
            .on_mouse_move(cx.listener(Self::drag))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .child(LiveText { live: cx.entity() })
    }
}
