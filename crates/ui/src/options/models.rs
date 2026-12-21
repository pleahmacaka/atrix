use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{self, Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt, ThemeStyled, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClickEvent, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable,
    Hsla, KeyDownEvent, Render, SharedString, Subscription, Window, div, px,
};

use super::Pick;
use super::slider::{self, Effort, EffortSlider};
use crate::menu;
use crate::motion;
use crate::style::Palette;

const SEARCH_MIN: usize = 8;

const LIST_HEIGHT: f32 = 340.;

const MORE: &str = "More models";

#[derive(Clone, PartialEq)]
pub struct Entry {
    pub value: String,
    pub name: SharedString,
    pub detail: Option<SharedString>,
}

pub struct Spec {
    pub key: SharedString,
    pub option: String,
    pub current: String,
    pub default: Option<String>,
    pub latest: Vec<Entry>,
    pub older: Vec<Entry>,
    pub pick: Pick,
    pub effort: Option<Effort>,
}

pub struct ModelMenu {
    spec: Rc<Spec>,
    current: String,
    focus: FocusHandle,
    query: Option<Entity<InputState>>,
    opened: HashSet<String>,
    hovered: Option<String>,
    effort: Option<Entity<EffortSlider>>,
    _query: Option<Subscription>,
}

impl EventEmitter<DismissEvent> for ModelMenu {}

impl Focusable for ModelMenu {
    fn focus_handle(&self, cx: &gpui_kit::App) -> FocusHandle {
        self.query
            .as_ref()
            .map_or_else(|| self.focus.clone(), |query| query.focus_handle(cx))
    }
}

fn provider(value: &str) -> &str {
    match value.split_once('/') {
        Some((provider, _)) if !provider.is_empty() => provider,
        _ => "",
    }
}

fn look(cx: &gpui_kit::App) -> (Palette, Hsla) {
    let palette = Palette::of(cx);
    let accent = cx.theme().primary.blend(palette.text.opacity(0.35));

    (palette, accent)
}

fn groups(entries: &[Entry]) -> Vec<(String, Vec<Entry>)> {
    let mut groups: Vec<(String, Vec<Entry>)> = Vec::new();
    for entry in entries {
        let key = provider(&entry.value);
        match groups.iter_mut().find(|(group, _)| group == key) {
            Some((_, pool)) => pool.push(entry.clone()),
            None => groups.push((key.to_owned(), vec![entry.clone()])),
        }
    }

    groups
}

impl ModelMenu {
    pub fn new(spec: Rc<Spec>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let searching = spec.latest.len() > SEARCH_MIN;
        let query = searching.then(|| cx.new(|cx| menu::field("Search", window, cx)));
        let subscription = query.as_ref().map(|query| {
            cx.subscribe(query, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
        });
        let effort = spec
            .effort
            .clone()
            .map(|effort| cx.new(|_| EffortSlider::new(effort)));
        let mut opened = HashSet::new();
        let key = provider(&spec.current);
        if !key.is_empty() {
            opened.insert(key.to_owned());
        }
        if spec.older.iter().any(|entry| entry.value == spec.current) {
            opened.insert(MORE.to_owned());
        }

        Self {
            current: spec.current.clone(),
            spec,
            focus: cx.focus_handle(),
            query,
            opened,
            hovered: None,
            effort,
            _query: subscription,
        }
    }

    fn filter(&self, cx: &gpui_kit::App) -> String {
        self.query
            .as_ref()
            .map(|query| query.read(cx).value().trim().to_lowercase())
            .unwrap_or_default()
    }

    fn toggle(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.opened.remove(key) {
            self.opened.insert(key.to_owned());
        }
        cx.notify();
    }

    fn choose(
        &mut self,
        value: String,
        default: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.current = value.clone();
        let pick = self.spec.pick.clone();
        pick(self.spec.option.clone(), value, default, window, cx);
        cx.emit(DismissEvent);
    }

    fn header(
        &self,
        key: &str,
        label: SharedString,
        count: usize,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (palette, _) = look(cx);
        let id = SharedString::from(format!("{}/group/{key}", self.spec.key));
        let hovered = self.hovered.as_deref() == Some(id.as_ref());
        let toggled = key.to_owned();
        let hover = id.to_string();

        div()
            .id(id.clone())
            .relative()
            .w_full()
            .rounded_lg()
            .cursor_pointer()
            .child(motion::highlight(
                SharedString::from(format!("{id}/hover")),
                hovered,
                palette.hover,
            ))
            .child(
                h_flex()
                    .relative()
                    .w_full()
                    .items_center()
                    .gap_1p5()
                    .px_2p5()
                    .py_1p5()
                    .text_xs()
                    .text_color(palette.muted)
                    .child(motion::chevron(
                        SharedString::from(format!("{id}/chevron")),
                        open,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_medium()
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_none()
                            .child(SharedString::from(count.to_string())),
                    ),
            )
            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                this.hover(&hover, *inside, cx);
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggled, cx)))
            .into_any_element()
    }

    fn hover(&mut self, key: &str, inside: bool, cx: &mut Context<Self>) {
        let next = if inside {
            Some(key.to_owned())
        } else if self.hovered.as_deref() == Some(key) {
            None
        } else {
            return;
        };
        if self.hovered != next {
            self.hovered = next;
            cx.notify();
        }
    }

    fn row(&self, entry: &Entry, cx: &mut Context<Self>) -> AnyElement {
        let (palette, accent) = look(cx);
        let id = SharedString::from(format!("{}/model/{}", self.spec.key, entry.value));
        let picked = entry.value == self.current;
        let default = self.spec.default.as_deref() == Some(entry.value.as_str());
        let hovered = self.hovered.as_deref() == Some(id.as_ref());
        let value = entry.value.clone();
        let hover = id.to_string();
        let muted = palette.muted;
        let text = if picked { accent } else { palette.text };

        div()
            .id(id.clone())
            .relative()
            .w_full()
            .rounded_lg()
            .cursor_pointer()
            .child(motion::highlight(
                SharedString::from(format!("{id}/hover")),
                hovered && !picked,
                palette.hover,
            ))
            .child(motion::highlight(
                SharedString::from(format!("{id}/picked")),
                picked,
                accent.opacity(0.12),
            ))
            .child(
                h_flex()
                    .relative()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .px_2p5()
                    .py_2()
                    .text_color(text)
                    .child(
                        Icon::new(IconName::Cpu)
                            .size_4()
                            .flex_none()
                            .text_color(if picked { accent } else { muted }),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().truncate().child(entry.name.clone()))
                            .children(entry.detail.clone().map(|detail| {
                                div()
                                    .text_xs()
                                    .truncate()
                                    .text_color(if picked { accent.opacity(0.8) } else { muted })
                                    .child(detail)
                            })),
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
                    .when(picked, |row| {
                        row.child(Icon::new(IconName::Check).size_3p5().flex_none())
                    }),
            )
            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                this.hover(&hover, *inside, cx);
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.choose(value.clone(), event.modifiers().control, window, cx);
            }))
            .into_any_element()
    }

    fn section(
        &self,
        key: &str,
        label: Option<SharedString>,
        entries: Vec<Entry>,
        filtering: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let shown = filtering || label.is_none() || self.opened.contains(key);
        if let Some(label) = label {
            out.push(self.header(key, label, entries.len(), shown, cx));
        }
        let body = motion::presence(
            SharedString::from(format!("{}/body/{key}", self.spec.key)),
            shown.then_some(()),
            window,
            cx,
        );
        let items: Vec<(String, Entry)> = entries
            .into_iter()
            .map(|entry| (entry.value.clone(), entry))
            .collect();
        let rows = motion::presence_list(
            SharedString::from(format!("{}/rows/{key}", self.spec.key)),
            items,
            window,
            cx,
        );
        let rows: Vec<AnyElement> = rows
            .iter()
            .map(|phase| motion::row(phase, self.row(&phase.value, cx)))
            .collect();
        let mut rows = Some(rows);
        out.push(
            motion::band(body, |_| {
                v_flex()
                    .w_full()
                    .gap_0p5()
                    .children(rows.take().unwrap_or_default())
                    .into_any_element()
            })
            .into_any_element(),
        );

        out
    }
}

impl Render for ModelMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (palette, _) = look(cx);
        let filter = self.filter(cx);
        let filtering = !filter.is_empty();
        let matches = |entry: &Entry| {
            !filtering
                || format!("{} {}", entry.value, entry.name)
                    .to_lowercase()
                    .contains(&filter)
        };
        let latest: Vec<Entry> = self
            .spec
            .latest
            .iter()
            .filter(|entry| matches(entry))
            .cloned()
            .collect();
        let older: Vec<Entry> = self
            .spec
            .older
            .iter()
            .filter(|entry| matches(entry))
            .cloned()
            .collect();

        let grouped = groups(&latest);
        let named = grouped.len() > 1;
        let mut list = Vec::new();
        for (key, pool) in grouped {
            let label = (named && !key.is_empty()).then(|| SharedString::from(key.clone()));
            list.extend(self.section(&key, label, pool, filtering, window, cx));
        }
        if !older.is_empty() {
            list.extend(self.section(MORE, Some(MORE.into()), older, filtering, window, cx));
        }

        let search = self.query.as_ref().map(|query| {
            div().px_1().pb_1().child(
                Input::new(query).appearance(false).small().prefix(
                    Icon::new(IconName::Search)
                        .size_4()
                        .text_color(palette.muted),
                ),
            )
        });
        let effort = self.effort.clone().map(|slider| {
            v_flex()
                .w_full()
                .pt_1()
                .child(div().mx_1().h(px(1.)).bg(palette.border))
                .child(div().px_3().pt_2().pb_1().child(slider))
        });

        v_flex()
            .id(SharedString::from(format!("{}/menu", self.spec.key)))
            .track_focus(&self.focus)
            .w(px(slider::WIDTH + 32.))
            .p_1()
            .popover_style(cx)
            .text_color(palette.text)
            .occlude()
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .capture_action(cx.listener(|_, _: &input::Escape, _, cx| cx.emit(DismissEvent)))
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(DismissEvent);
                }
            }))
            .children(search)
            .child(
                v_flex()
                    .id(SharedString::from(format!("{}/list", self.spec.key)))
                    .w_full()
                    .max_h(px(LIST_HEIGHT))
                    .overflow_y_scroll()
                    .gap_0p5()
                    .children(list),
            )
            .children(effort)
    }
}
