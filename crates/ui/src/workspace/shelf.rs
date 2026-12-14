use std::path::PathBuf;
use std::rc::Rc;

use anyhow::Context as _;
use atrix_client::Agent;
use atrix_client::extensions::{Extensions, Scope};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputState, Textarea, TextareaState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, Context, Entity, SharedString, Window, div, rgba};

use super::Workspace;
use super::preferences::{reveal, row};
use crate::style::Palette;
use crate::{menu, motion};

pub(super) type Change = Rc<dyn Fn(Scope, &mut Window, &mut App)>;

#[derive(Clone)]
pub(super) struct Draft<F> {
    pub serial: usize,
    pub key: Option<String>,
    pub scope: Scope,
    pub form: F,
}

pub(super) struct Shelf<F> {
    pub dir: PathBuf,
    pub extensions: Extensions,
    pub agents: Rc<Vec<Agent>>,
    pub draft: Option<Draft<F>>,
    serial: usize,
    armed: Option<String>,
    pub error: Option<SharedString>,
}

impl<F> Shelf<F> {
    pub fn new(dir: PathBuf) -> Self {
        Shelf {
            extensions: Extensions::load(&dir),
            dir,
            agents: Rc::new(Vec::new()),
            draft: None,
            serial: 0,
            armed: None,
            error: None,
        }
    }

    pub fn open(&mut self, key: Option<String>, scope: Scope, form: F) {
        self.serial += 1;
        self.draft = Some(Draft {
            serial: self.serial,
            key,
            scope,
            form,
        });
        self.armed = None;
        self.error = None;
    }

    pub fn settle(&mut self, result: anyhow::Result<()>) {
        let saved = result.and_then(|()| {
            self.extensions
                .save(&self.dir)
                .context("Cannot save the settings")
        });
        self.error = saved
            .err()
            .map(|error| format!("{error:#}. Check the data folder and try again.").into());
    }

    fn confirm(&mut self, key: &str) -> bool {
        if self.armed.as_deref() != Some(key) {
            self.armed = Some(key.to_owned());
            return false;
        }

        self.armed = None;
        if self
            .draft
            .as_ref()
            .is_some_and(|draft| draft.key.as_deref() == Some(key))
        {
            self.draft = None;
        }

        true
    }
}

pub(super) trait Editor: Render + Sized {
    type Form: Clone + 'static;

    const ID: &'static str;

    const SKILLS: bool;

    fn create(dir: PathBuf) -> Self;

    fn shelf(&self) -> &Shelf<Self::Form>;

    fn shelf_mut(&mut self) -> &mut Shelf<Self::Form>;

    fn toggle(&mut self, key: &str, on: bool, cx: &mut Context<Self>);

    fn edit(&mut self, key: Option<String>, window: &mut Window, cx: &mut Context<Self>);

    fn delete(&mut self, key: &str, cx: &mut Context<Self>);

    fn commit(&mut self, cx: &mut Context<Self>);

    fn fields(
        &self,
        draft: &Draft<Self::Form>,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement;
}

impl Workspace {
    pub(super) fn render_shelf<T: Editor>(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(dir) = cx.global::<crate::Profile>().data_dir.clone() else {
            return div().into_any_element();
        };
        let agents = self.agents.clone();
        let id = SharedString::from(format!("settings-{}", T::ID));
        let view = window.use_keyed_state(id, cx, |_, _| T::create(dir));
        view.update(cx, |this, _| this.shelf_mut().agents = agents);

        view.into_any_element()
    }
}

#[derive(Clone)]
pub(super) struct Entry {
    pub key: String,
    pub title: String,
    pub summary: String,
    pub enabled: bool,
}

pub(super) fn list<T: Editor>(
    this: &T,
    entries: Vec<Entry>,
    adder: (&'static str, AnyElement),
    palette: &Palette,
    window: &mut Window,
    cx: &mut Context<T>,
) -> AnyElement {
    let entries = entries
        .into_iter()
        .map(|entry| (entry.key.clone(), entry))
        .collect();
    let rows: Vec<AnyElement> =
        motion::presence_list(format!("{}-entries", T::ID), entries, window, cx)
            .iter()
            .map(|phase| {
                let entry = render_entry(this, &phase.value, palette, window, cx);
                motion::row(phase, entry)
            })
            .collect();
    let (title, controls) = adder;
    let add = reveal(
        format!("{}-add", T::ID),
        this.shelf().draft.is_none(),
        row(title).child(controls),
        window,
        cx,
    );
    let draft = this
        .shelf()
        .draft
        .clone()
        .map(|draft| (draft.serial, draft));
    let draft = motion::presence_by(format!("{}-draft", T::ID), draft, window, cx);
    let editor = motion::band(draft, |draft| {
        render_draft(this, draft, palette, window, cx)
    });

    v_flex()
        .children(rows)
        .child(add)
        .child(editor)
        .into_any_element()
}

fn render_entry<T: Editor>(
    this: &T,
    entry: &Entry,
    palette: &Palette,
    window: &mut Window,
    cx: &mut Context<T>,
) -> AnyElement {
    let id = |part: &str| SharedString::from(format!("{}-{part}/{}", T::ID, entry.key));
    let armed = this.shelf().armed.as_deref() == Some(entry.key.as_str());
    let key = entry.key.clone();
    let enabled = Switch::new(id("on"))
        .checked(entry.enabled)
        .cursor_pointer()
        .on_click(cx.listener({
            let key = key.clone();
            move |this, checked: &bool, _, cx| this.toggle(&key, *checked, cx)
        }));
    let edit = Button::new(id("edit"))
        .small()
        .ghost()
        .icon(Icon::new(IconName::Pencil))
        .cursor_pointer()
        .on_click(cx.listener({
            let key = key.clone();
            move |this, _, window, cx| this.edit(Some(key.clone()), window, cx)
        }));
    let shown = motion::presence(id("remove"), Some(armed), window, cx);
    let remove = motion::slot(shown, |armed| {
        let key = key.clone();
        let button = Button::new(SharedString::from(format!("{}/{armed}", id("remove"))))
            .small()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.shelf_mut().confirm(&key) {
                    this.delete(&key, cx);
                } else {
                    cx.notify();
                }
            }));
        if *armed {
            button.danger().label("Remove").into_any_element()
        } else {
            button
                .ghost()
                .icon(Icon::new(IconName::Trash))
                .into_any_element()
        }
    });

    motion::edge(h_flex())
        .justify_between()
        .items_center()
        .gap_6()
        .border_t_1()
        .border_color(rgba(0xffffff0d))
        .py_2p5()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(SharedString::from(entry.title.clone()))
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.muted)
                        .truncate()
                        .child(SharedString::from(entry.summary.clone())),
                ),
        )
        .child(
            h_flex()
                .flex_none()
                .gap_1()
                .items_center()
                .child(enabled)
                .child(edit)
                .child(remove),
        )
        .into_any_element()
}

fn render_draft<T: Editor>(
    this: &T,
    draft: &Draft<T::Form>,
    palette: &Palette,
    window: &mut Window,
    cx: &mut Context<T>,
) -> AnyElement {
    let view = cx.entity().downgrade();
    let change: Change = Rc::new(move |scope: Scope, _: &mut Window, cx: &mut App| {
        let _ = view.update(cx, |this, cx| {
            if let Some(draft) = this.shelf_mut().draft.as_mut() {
                draft.scope = scope;
            }
            cx.notify();
        });
    });
    let fields = this.fields(draft, palette, window, cx);
    let scope = editor(
        &format!("{}-draft/{}", T::ID, draft.serial),
        &draft.scope,
        &this.shelf().agents,
        T::SKILLS,
        window,
        cx,
        change,
    );
    let actions = h_flex()
        .justify_end()
        .gap_2()
        .child(
            Button::new(SharedString::from(format!("{}-cancel", T::ID)))
                .small()
                .ghost()
                .label("Cancel")
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    let shelf = this.shelf_mut();
                    shelf.draft = None;
                    shelf.error = None;
                    cx.notify();
                })),
        )
        .child(
            Button::new(SharedString::from(format!("{}-save", T::ID)))
                .small()
                .primary()
                .label("Save")
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.commit(cx))),
        );

    v_flex()
        .gap_2()
        .pt_2p5()
        .pb_3()
        .border_t_1()
        .border_color(rgba(0xffffff0d))
        .child(fields)
        .child(scope)
        .child(actions)
        .into_any_element()
}

pub(super) struct Chip {
    pub id: SharedString,
    pub label: SharedString,
    pub on: bool,
    pub enabled: bool,
}

pub(super) fn chip(
    chip: Chip,
    window: &mut Window,
    cx: &mut App,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let palette = Palette::of(cx);
    let hover = palette.hover;
    let base = div()
        .id(chip.id.clone())
        .relative()
        .px_2p5()
        .py_1()
        .rounded_lg()
        .border_1()
        .border_color(palette.border)
        .text_sm()
        .child(motion::highlight(
            SharedString::from(format!("{}/on", chip.id)),
            chip.on,
            palette.selected,
        ))
        .child(div().relative().child(chip.label));

    if !chip.enabled {
        return base
            .text_color(palette.muted)
            .opacity(0.5)
            .into_any_element();
    }

    let base = base.cursor_pointer().on_click(click);

    motion::hovered(chip.id, base, window, cx, move |chip, t| {
        chip.bg(hover.opacity(t))
    })
    .into_any_element()
}

pub(super) fn editor(
    key: &str,
    scope: &Scope,
    agents: &[Agent],
    skills: bool,
    window: &mut Window,
    cx: &mut App,
    change: Change,
) -> AnyElement {
    let global = scope.global;
    let toggled = {
        let change = change.clone();
        let scope = scope.clone();
        move |checked: &bool, window: &mut Window, cx: &mut App| {
            let scope = Scope {
                global: *checked,
                ..scope.clone()
            };
            change(scope, window, cx);
        }
    };
    let switch = row("Global").child(
        Switch::new(SharedString::from(format!("{key}/global")))
            .checked(global)
            .cursor_pointer()
            .on_click(toggled),
    );
    let chips: Vec<AnyElement> = agents
        .iter()
        .map(|agent| {
            let harness = agent.harness.clone();
            let enabled = !skills || agent.skills;
            let entry = Chip {
                id: SharedString::from(format!("{key}/harness/{harness}")),
                label: crate::agents::name(&harness).into(),
                on: enabled && scope.harnesses.contains(&harness),
                enabled,
            };
            let (change, scope) = (change.clone(), scope.clone());

            chip(entry, window, cx, move |_, window, cx| {
                let mut scope = scope.clone();
                scope.toggle(&harness);
                change(scope, window, cx);
            })
        })
        .collect();
    let chips = h_flex().flex_wrap().gap_1p5().pb_2p5().children(chips);

    v_flex()
        .child(switch)
        .child(reveal(
            format!("{key}/harnesses"),
            !global,
            chips,
            window,
            cx,
        ))
        .into_any_element()
}

pub(super) fn field(
    label: &'static str,
    palette: &Palette,
    control: impl IntoElement,
) -> gpui_kit::Div {
    v_flex()
        .gap_1()
        .child(div().text_sm().text_color(palette.muted).child(label))
        .child(control)
}

pub(super) fn input(
    state: &Entity<InputState>,
    window: &Window,
    cx: &App,
) -> impl IntoElement + use<> {
    menu::editable(state).child(menu::input(state, window, cx, |input| input.small()))
}

pub(super) fn area(state: &Entity<TextareaState>) -> impl IntoElement + use<> {
    Textarea::new(state).text_sm()
}
