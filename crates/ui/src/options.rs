use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use agent_client_protocol::v1::schema::{
    SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOption,
    SessionConfigSelectOptions, SessionConfigValueId,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, AnyElement, App, Hsla, SharedString, Window, div, px};

use crate::menu::Dropdown;
use crate::motion;
use crate::picker::{self, Choice};
use crate::style::Palette;

mod slider;

const SHOWN: [SessionConfigOptionCategory; 2] = [
    SessionConfigOptionCategory::Model,
    SessionConfigOptionCategory::ThoughtLevel,
];

const AGENT_DEFAULT: &str = "default";

const HINT: &str = "Ctrl + Click to set as default";

const MENU_WIDTH: f32 = 264.;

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

#[derive(Clone)]
struct Models {
    id: String,
    current: String,
    default: Option<String>,
    pick: Pick,
    muted: Hsla,
}

impl Models {
    fn item(&self, option: &SessionConfigSelectOption) -> PopupMenuItem {
        let value = option.value.0.to_string();
        let label = SharedString::from(option.name.clone());
        let current = value == self.current;
        let default = self.default.as_deref() == Some(value.as_str());
        let muted = self.muted;
        let id = self.id.clone();
        let pick = self.pick.clone();

        PopupMenuItem::element(move |_, _| {
            h_flex()
                .flex_1()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex_none()
                                .size_3p5()
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(current, |slot| {
                                    slot.child(Icon::new(IconName::Check).xsmall())
                                }),
                        )
                        .child(div().truncate().child(label.clone())),
                )
                .when(default, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child("default"),
                    )
                })
        })
        .on_click(move |event, window, cx| {
            pick(
                id.clone(),
                value.clone(),
                event.modifiers().control,
                window,
                cx,
            );
        })
    }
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

        let models = Models {
            default: self.defaults.get(&model.id).cloned(),
            id: model.id,
            current: model.current,
            pick: self.pick.clone(),
            muted: self.palette.muted,
        };
        let (latest, older) = split_latest(model.choices);
        let older = Rc::new(older);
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

        trigger
            .dropdown(Anchor::BottomLeft, move |menu, window, cx| {
                let mut menu = menu.min_w(px(MENU_WIDTH));
                for option in latest.iter() {
                    menu = menu.item(models.item(option));
                }

                if !older.is_empty() {
                    let models = models.clone();
                    let older = older.clone();
                    menu = menu.submenu("More models", window, cx, move |sub, _, _| {
                        older.iter().fold(sub.min_w(px(MENU_WIDTH)), |sub, option| {
                            sub.item(models.item(option))
                        })
                    });
                }

                if let Some(effort) = effort.clone() {
                    let slider = cx.new(|_| slider::EffortSlider::new(effort));
                    menu = menu.separator();
                    menu = menu
                        .item(PopupMenuItem::element(move |_, _| slider.clone()).disabled(true));
                }

                menu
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
