use std::collections::BTreeMap;
use std::rc::Rc;

use agent_client_protocol::v1::schema::{
    SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOption,
    SessionConfigSelectOptions, SessionConfigValueId,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, SharedString, Window};

use crate::motion;
use crate::picker::{self, Choice};
use crate::style::Palette;

const SHOWN: [SessionConfigOptionCategory; 2] = [
    SessionConfigOptionCategory::Model,
    SessionConfigOptionCategory::ThoughtLevel,
];

const AGENT_DEFAULT: &str = "default";

const HINT: &str = "Ctrl + Click to set as default";

pub type Pick = Rc<dyn Fn(String, String, bool, &mut Window, &mut App)>;

struct Setting {
    id: String,
    current: String,
    label: String,
    choices: Vec<SessionConfigSelectOption>,
    model: bool,
}

fn pickers(options: &[SessionConfigOption]) -> Vec<Setting> {
    SHOWN
        .iter()
        .filter_map(|category| {
            let option = options
                .iter()
                .find(|option| option.category.as_ref() == Some(category))?;
            let SessionConfigKind::Select(select) = &option.kind else {
                return None;
            };
            let all = flat(&select.options);
            let current = select.current_value.0.to_string();
            let label = all
                .iter()
                .find(|choice| choice.value == select.current_value)
                .map_or_else(|| current.clone(), |choice| choice.name.clone());
            let choices = all
                .into_iter()
                .filter(|choice| &*choice.value.0 != AGENT_DEFAULT)
                .collect();

            Some(Setting {
                id: option.id.0.to_string(),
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

fn family(name: &str) -> (String, Vec<u32>) {
    let family = name
        .chars()
        .filter(|c| !c.is_ascii_digit() && *c != '.')
        .collect::<String>()
        .trim()
        .to_lowercase();
    let version = name
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|number| number.parse().ok())
        .collect();

    (family, version)
}

fn split_latest(
    choices: Vec<SessionConfigSelectOption>,
) -> (
    Vec<SessionConfigSelectOption>,
    Vec<SessionConfigSelectOption>,
) {
    let keys: Vec<_> = choices.iter().map(|choice| family(&choice.name)).collect();
    let newest = |index: usize| {
        let (name, version) = &keys[index];
        !keys
            .iter()
            .enumerate()
            .any(|(other, (other_name, other_version))| {
                other_name == name
                    && (other_version > version || (other_version == version && other < index))
            })
    };

    let (latest, older): (Vec<_>, Vec<_>) = choices
        .into_iter()
        .enumerate()
        .partition(|(index, _)| newest(*index));

    (
        latest.into_iter().map(|(_, choice)| choice).collect(),
        older.into_iter().map(|(_, choice)| choice).collect(),
    )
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
    key: impl Into<SharedString>,
    options: &[SessionConfigOption],
    defaults: &BTreeMap<String, String>,
    pick: &Pick,
    palette: &Palette,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let key = key.into();

    h_flex()
        .gap_0p5()
        .children(pickers(options).into_iter().map(|picker| {
            let id = SharedString::from(format!("{key}/{}", picker.id));
            let label = motion::presence(id.clone(), Some(picker.label.clone()), window, cx);
            let choices = if picker.model {
                let (latest, older) = split_latest(picker.choices);
                latest.into_iter().chain(older).collect()
            } else {
                picker.choices
            };
            let default = defaults.get(&picker.id).cloned();
            let choice = |option: SessionConfigSelectOption| {
                let value = option.value.0.to_string();
                Choice {
                    tag: (default.as_deref() == Some(value.as_str())).then(|| "default".into()),
                    label: option.name.into(),
                    value,
                }
            };
            let choices = choices.into_iter().map(choice).collect();
            let option = picker.id;
            let pick = pick.clone();
            let trigger = Button::new(id.clone())
                .ghost()
                .xsmall()
                .child(motion::slot(label, |label| {
                    SharedString::from(label.clone()).into_any_element()
                }))
                .when(!picker.model, |button| button.text_color(palette.muted))
                .cursor_pointer();

            picker::Picker::new(
                id,
                trigger,
                choices,
                picker.current,
                Rc::new(move |value, default, window, cx| {
                    pick(option.clone(), value, default, window, cx)
                }),
            )
            .hint((!crate::workspace::MOBILE).then_some(HINT))
        }))
}
