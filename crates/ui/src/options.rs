use std::rc::Rc;

use agent_client_protocol::v1::schema::{
    SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOption,
    SessionConfigSelectOptions, SessionConfigValueId,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, App, SharedString, Window, px};

use crate::style::Palette;

const SHOWN: [SessionConfigOptionCategory; 2] = [
    SessionConfigOptionCategory::Model,
    SessionConfigOptionCategory::ThoughtLevel,
];

pub type Pick = Rc<dyn Fn(String, String, &mut Window, &mut App)>;

struct Picker {
    id: String,
    title: String,
    current: String,
    label: String,
    choices: Vec<SessionConfigSelectOption>,
    model: bool,
}

fn pickers(options: &[SessionConfigOption]) -> Vec<Picker> {
    SHOWN
        .iter()
        .filter_map(|category| {
            let option = options
                .iter()
                .find(|option| option.category.as_ref() == Some(category))?;
            let SessionConfigKind::Select(select) = &option.kind else {
                return None;
            };
            let choices = flat(&select.options);
            let current = select.current_value.0.to_string();
            let label = choices
                .iter()
                .find(|choice| choice.value == select.current_value)
                .map_or_else(|| current.clone(), |choice| choice.name.clone());

            Some(Picker {
                id: option.id.0.to_string(),
                title: option.name.clone(),
                current,
                label,
                choices,
                model: *category == SessionConfigOptionCategory::Model,
            })
        })
        .collect()
}

fn flat(options: &SessionConfigSelectOptions) -> Vec<SessionConfigSelectOption> {
    match options {
        SessionConfigSelectOptions::Ungrouped(options) => options.clone(),
        SessionConfigSelectOptions::Grouped(groups) => groups
            .iter()
            .flat_map(|group| group.options.iter().cloned())
            .collect(),
        _ => Vec::new(),
    }
}

pub fn choose(options: &mut [SessionConfigOption], id: &str, value: &str) {
    for option in options.iter_mut() {
        if &*option.id.0 == id
            && let SessionConfigKind::Select(select) = &mut option.kind
        {
            select.current_value = SessionConfigValueId::new(value);
        }
    }
}

pub fn chosen(options: &[SessionConfigOption]) -> Vec<(String, String)> {
    pickers(options)
        .into_iter()
        .map(|picker| (picker.id, picker.current))
        .collect()
}

pub fn render(
    key: &'static str,
    options: &[SessionConfigOption],
    pick: &Pick,
    palette: &Palette,
) -> impl IntoElement {
    h_flex()
        .gap_0p5()
        .children(pickers(options).into_iter().enumerate().map(|(n, picker)| {
            let pick = pick.clone();
            let id = picker.id.clone();
            let current = picker.current.clone();
            let choices = picker.choices.clone();
            let title = picker.title.clone();

            Button::new((key, n))
                .ghost()
                .xsmall()
                .label(SharedString::from(picker.label))
                .when(!picker.model, |button| button.text_color(palette.muted))
                .cursor_pointer()
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                    let mut menu = menu
                        .min_w(px(200.))
                        .max_h(px(360.))
                        .scrollable(true)
                        .label(title.clone());
                    for choice in &choices {
                        let pick = pick.clone();
                        let id = id.clone();
                        let value = choice.value.0.to_string();
                        menu = menu.item(
                            PopupMenuItem::new(choice.name.clone())
                                .checked(*choice.value.0 == *current)
                                .on_click(move |_, window, cx| {
                                    pick(id.clone(), value.clone(), window, cx);
                                }),
                        );
                    }
                    menu
                })
        }))
}
