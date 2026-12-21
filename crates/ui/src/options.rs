use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use agent_client_protocol::v1::schema::{
    SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOption,
    SessionConfigSelectOptions, SessionConfigValueId,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, AnyElement, App, SharedString, Window};

use crate::menu::Dropdown;
use crate::motion;
use crate::picker::{self, Choice};
use crate::style::Palette;

mod models;
mod slider;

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
    category: SessionConfigOptionCategory,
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
                category: (*category).clone(),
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
    let mut best: HashMap<&str, usize> = HashMap::new();
    for (index, (name, version)) in keys.iter().enumerate() {
        best.entry(name)
            .and_modify(|kept| {
                if version > &keys[*kept].1 {
                    *kept = index;
                }
            })
            .or_insert(index);
    }
    let newest = |index: usize| best.get(keys[index].0.as_str()) == Some(&index);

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

struct View<'a> {
    key: SharedString,
    defaults: &'a BTreeMap<String, String>,
    pick: &'a Pick,
    palette: &'a Palette,
}

impl View<'_> {
    fn picker(&self, picker: Setting, window: &mut Window, cx: &mut App) -> AnyElement {
        let id = SharedString::from(format!("{}/{}", self.key, picker.id));
        let label = motion::presence(id.clone(), Some(picker.label.clone()), window, cx);
        let choices = if picker.category == SessionConfigOptionCategory::Model {
            let (latest, older) = split_latest(picker.choices);
            latest.into_iter().chain(older).collect()
        } else {
            picker.choices
        };
        let default = self.defaults.get(&picker.id).cloned();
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
        let pick = self.pick.clone();
        let trigger = Button::new(id.clone())
            .ghost()
            .xsmall()
            .child(motion::slot(label, |label| {
                SharedString::from(label.clone()).into_any_element()
            }))
            .when(
                picker.category != SessionConfigOptionCategory::Model,
                |button| button.text_color(self.palette.muted),
            )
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
        .into_any_element()
    }

    fn merged(
        &self,
        model: Setting,
        effort: Option<Setting>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let id = SharedString::from(format!("{}/{}", self.key, model.id));
        let title = match &effort {
            Some(effort) if !effort.label.is_empty() => format!("{} {}", model.label, effort.label),
            _ => model.label.clone(),
        };
        let label = motion::presence(id.clone(), Some(title), window, cx);
        let trigger = Button::new(id)
            .ghost()
            .xsmall()
            .child(motion::slot(label, |label| {
                SharedString::from(label.clone()).into_any_element()
            }))
            .cursor_pointer();

        let (latest, older) = split_latest(model.choices);
        let entry = |option: SessionConfigSelectOption| models::Entry {
            value: option.value.0.to_string(),
            name: option.name.into(),
            detail: option.description.map(SharedString::from),
        };
        let effort = effort.and_then(|effort| {
            let current = effort.current;
            let option = effort.id;
            let stops: Vec<slider::Stop> = effort
                .choices
                .into_iter()
                .map(|choice| slider::Stop {
                    value: choice.value.0.to_string(),
                    label: choice.name,
                })
                .collect();
            if stops.is_empty() {
                return None;
            }
            let index = stops
                .iter()
                .position(|stop| stop.value == current)
                .unwrap_or(0);
            let slider_id = SharedString::from(format!("{}/{}", self.key, option));
            let option_id = option.clone();
            let pick = self.pick.clone();
            let pick: slider::Pick = Rc::new(move |value, default, window, cx| {
                pick(option_id.clone(), value, default, window, cx)
            });

            Some(slider::Effort {
                id: slider_id,
                stops,
                current: index,
                pick,
            })
        });
        let spec = Rc::new(models::Spec {
            key: self.key.clone(),
            default: self.defaults.get(&model.id).cloned(),
            option: model.id,
            current: model.current,
            latest: latest.into_iter().map(entry).collect(),
            older: older.into_iter().map(entry).collect(),
            pick: self.pick.clone(),
            effort,
        });

        trigger
            .panel(Anchor::BottomLeft, move |window, cx| {
                let spec = spec.clone();
                cx.new(|cx| models::ModelMenu::new(spec, window, cx))
            })
            .into_any_element()
    }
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
    let view = View {
        key: key.into(),
        defaults,
        pick,
        palette,
    };
    let mut model = None;
    let mut effort = None;
    let mut others = Vec::new();

    for picker in pickers(options) {
        if picker.category == SessionConfigOptionCategory::Model && model.is_none() {
            model = Some(picker);
        } else if picker.category == SessionConfigOptionCategory::ThoughtLevel && effort.is_none() {
            effort = Some(picker);
        } else {
            others.push(picker);
        }
    }

    let mut children = Vec::new();
    if let Some(model) = model {
        children.push(view.merged(model, effort, window, cx));
    } else if let Some(effort) = effort {
        children.push(view.picker(effort, window, cx));
    }
    for picker in others {
        children.push(view.picker(picker, window, cx));
    }

    h_flex().gap_0p5().children(children)
}
