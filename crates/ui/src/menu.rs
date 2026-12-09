use gpui_kit::assets::IconName;
use gpui_kit::component::input::{self, InputState};
use gpui_kit::component::menu::{ContextMenu, ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::{App, ClipboardItem, Context, Div, Entity, Focusable, Styled, Window, div};

pub fn field(
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<InputState>,
) -> InputState {
    InputState::new(window, cx)
        .placeholder(placeholder)
        .context_menu(false)
}

pub fn editable(state: &Entity<InputState>) -> ContextMenu<Div> {
    let state = state.clone();

    div().cursor_text().context_menu(move |menu, _, cx| {
        let empty = !state.read(cx).is_copyable();

        menu.action_context(state.focus_handle(cx))
            .menu_with_icon_and_disabled("Cut", IconName::Scissors, Box::new(input::Cut), empty)
            .menu_with_icon_and_disabled("Copy", IconName::Copy, Box::new(input::Copy), empty)
            .menu_with_icon("Paste", IconName::ClipboardPaste, Box::new(input::Paste))
            .separator()
            .menu_with_icon(
                "Select all",
                IconName::TextCursorInput,
                Box::new(input::SelectAll),
            )
    })
}

pub fn copy(label: &'static str, icon: IconName, text: String) -> PopupMenuItem {
    PopupMenuItem::new(label)
        .icon(icon)
        .on_click(move |_, _, cx: &mut App| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
        })
}

pub fn copy_message(
    text: String,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu {
    move |popup, _, _| popup.item(copy("Copy message", IconName::Copy, text.clone()))
}
