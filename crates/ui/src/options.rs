use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use agent_client_protocol::v1::schema::{
    SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelect,
    SessionConfigSelectOption, SessionConfigSelectOptions, SessionConfigValueId,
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

const AGENT_DEFAULT: &str = "default";

pub type Offered = Arc<Vec<SessionConfigOption>>;

pub type Pick = Rc<dyn Fn(String, String, bool, &mut Window, &mut App)>;

struct Setting<'a> {
    id: &'a str,
    select: &'a SessionConfigSelect,
}

impl Setting<'_> {
    fn current(&self) -> &str {
        &self.select.current_value.0
    }

    fn label(&self) -> &str {
        flat(&self.select.options)
            .into_iter()
            .find(|choice| choice.value == self.select.current_value)
            .map_or_else(|| self.current(), |choice| &choice.name)
    }

    fn choices(&self) -> Vec<SessionConfigSelectOption> {
        flat(&self.select.options)
            .into_iter()
            .filter(|choice| &*choice.value.0 != AGENT_DEFAULT)
            .cloned()
            .collect()
    }
}

fn setting(
    options: &[SessionConfigOption],
    category: SessionConfigOptionCategory,
) -> Option<Setting<'_>> {
    let option = options
        .iter()
        .find(|option| option.category.as_ref() == Some(&category))?;

    match &option.kind {
        SessionConfigKind::Select(select) => Some(Setting {
            id: &option.id.0,
            select,
        }),
        _ => None,
    }
}

fn flat(options: &SessionConfigSelectOptions) -> Vec<&SessionConfigSelectOption> {
    match options {
        SessionConfigSelectOptions::Ungrouped(options) => options.iter().collect(),
        SessionConfigSelectOptions::Grouped(groups) => {
            groups.iter().flat_map(|group| &group.options).collect()
        }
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
    [
        SessionConfigOptionCategory::Model,
        SessionConfigOptionCategory::ThoughtLevel,
    ]
    .into_iter()
    .filter_map(|category| setting(options, category))
    .map(|setting| (setting.id.to_owned(), setting.current().to_owned()))
    .collect()
}

struct View<'a> {
    key: SharedString,
    options: &'a Offered,
    defaults: &'a BTreeMap<String, String>,
    pick: &'a Pick,
    palette: &'a Palette,
}

impl View<'_> {
    fn trigger(
        &self,
        id: SharedString,
        label: String,
        window: &mut Window,
        cx: &mut App,
    ) -> Button {
        let label = motion::presence(id.clone(), Some(label), window, cx);

        Button::new(id)
            .ghost()
            .xsmall()
            .child(motion::inline(label, |label| {
                SharedString::from(label.clone()).into_any_element()
            }))
            .cursor_pointer()
    }

    fn effort(&self, effort: Setting<'_>, window: &mut Window, cx: &mut App) -> AnyElement {
        let id = SharedString::from(format!("{}/{}", self.key, effort.id));
        let default = self.defaults.get(effort.id);
        let choices = effort
            .choices()
            .into_iter()
            .map(|option| {
                let value = option.value.0.to_string();
                Choice {
                    tag: (default == Some(&value)).then(|| "default".into()),
                    label: option.name.into(),
                    value,
                }
            })
            .collect();
        let trigger = self
            .trigger(id.clone(), effort.label().to_owned(), window, cx)
            .text_color(self.palette.muted);
        let option = effort.id.to_owned();
        let pick = self.pick.clone();

        picker::Picker::new(
            id,
            trigger,
            choices,
            effort.current().to_owned(),
            Rc::new(move |value, default, window, cx| {
                pick(option.clone(), value, default, window, cx)
            }),
        )
        .into_any_element()
    }

    fn merged(
        &self,
        model: Setting<'_>,
        effort: Option<Setting<'_>>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let id = SharedString::from(format!("{}/{}", self.key, model.id));
        let title = match effort.as_ref().map(Setting::label) {
            Some(effort) if !effort.is_empty() => format!("{} {effort}", model.label()),
            _ => model.label().to_owned(),
        };
        let trigger = self.trigger(id, title, window, cx);
        let options = self.options.clone();
        let key = self.key.clone();
        let default = self.defaults.get(model.id).cloned();
        let pick = self.pick.clone();

        trigger
            .panel(Anchor::BottomRight, move |window, cx| {
                let spec = Rc::new(spec(&options, &key, default.clone(), &pick));
                cx.new(|cx| models::ModelMenu::new(spec, window, cx))
            })
            .into_any_element()
    }
}

fn spec(
    options: &[SessionConfigOption],
    key: &SharedString,
    default: Option<String>,
    pick: &Pick,
) -> models::Spec {
    let model = setting(options, SessionConfigOptionCategory::Model);
    let (option, current, choices) = model
        .map(|model| {
            (
                model.id.to_owned(),
                model.current().to_owned(),
                model.choices(),
            )
        })
        .unwrap_or_default();
    let (latest, older) = split_latest(choices);
    let entry = |option: SessionConfigSelectOption| models::Entry {
        value: option.value.0.to_string(),
        name: option.name.into(),
    };

    models::Spec {
        key: key.clone(),
        option,
        current,
        default,
        latest: latest.into_iter().map(entry).collect(),
        older: older.into_iter().map(entry).collect(),
        pick: pick.clone(),
        effort: setting(options, SessionConfigOptionCategory::ThoughtLevel)
            .and_then(|effort| stops(effort, key, pick)),
    }
}

fn stops(effort: Setting<'_>, key: &SharedString, pick: &Pick) -> Option<slider::Effort> {
    let stops: Vec<_> = effort
        .choices()
        .into_iter()
        .map(|choice| slider::Stop {
            value: choice.value.0.to_string(),
            label: choice.name,
        })
        .collect();
    if stops.is_empty() {
        return None;
    }

    let current = stops
        .iter()
        .position(|stop| stop.value == effort.current())
        .unwrap_or(0);
    let option = effort.id.to_owned();
    let pick = pick.clone();

    Some(slider::Effort {
        id: SharedString::from(format!("{key}/{option}")),
        stops,
        current,
        pick: Rc::new(move |value, default, window, cx| {
            pick(option.clone(), value, default, window, cx)
        }),
    })
}

pub fn render(
    key: impl Into<SharedString>,
    options: &Offered,
    defaults: &BTreeMap<String, String>,
    pick: &Pick,
    palette: &Palette,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let view = View {
        key: key.into(),
        options,
        defaults,
        pick,
        palette,
    };
    let model = setting(options, SessionConfigOptionCategory::Model);
    let effort = setting(options, SessionConfigOptionCategory::ThoughtLevel);
    let control = match (model, effort) {
        (Some(model), effort) => Some(view.merged(model, effort, window, cx)),
        (None, Some(effort)) => Some(view.effort(effort, window, cx)),
        (None, None) => None,
    };

    h_flex().gap_0p5().children(control)
}
