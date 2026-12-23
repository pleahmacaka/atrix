use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, AnyElement, App, Div, Global, SharedString, Window, div, px, relative, rems,
};

use crate::style::Palette;
use crate::{agents, motion};

#[derive(Clone, PartialEq)]
pub enum Kind {
    App,
    Agent(String),
    Model,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Progress {
    Fraction(f32),
    Indeterminate,
}

#[derive(Clone, Copy, PartialEq)]
pub enum State {
    Running,
    Done,
    Failed,
    Actionable,
}

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct Action {
    id: &'static str,
    icon: IconName,
    label: &'static str,
    run: Handler,
}

#[derive(Clone)]
pub struct Item {
    pub id: SharedString,
    pub kind: Kind,
    pub title: SharedString,
    pub detail: Option<SharedString>,
    pub progress: Option<Progress>,
    pub state: State,
    pub actions: Vec<Action>,
    pub dismissible: bool,
    pub read: bool,
}

impl Item {
    pub fn new(
        id: impl Into<SharedString>,
        kind: Kind,
        title: impl Into<SharedString>,
        state: State,
    ) -> Self {
        Self {
            id: id.into(),
            kind,
            title: title.into(),
            detail: None,
            progress: None,
            state,
            actions: Vec::new(),
            dismissible: false,
            read: false,
        }
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn progress(mut self, progress: Progress) -> Self {
        self.progress = Some(progress);
        self
    }

    pub fn action(
        mut self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.actions.push(Action {
            id,
            icon,
            label,
            run: Rc::new(run),
        });
        self
    }

    pub fn dismissible(mut self) -> Self {
        self.dismissible = true;
        self
    }

    fn shows(&self, other: &Self) -> bool {
        let actions = |item: &Self| {
            let ids = item.actions.iter().map(|action| action.id);
            ids.collect::<Vec<_>>()
        };

        self.id == other.id
            && self.kind == other.kind
            && self.title == other.title
            && self.detail == other.detail
            && self.progress == other.progress
            && self.state == other.state
            && self.dismissible == other.dismissible
            && actions(self) == actions(other)
    }
}

#[derive(Default)]
pub struct Inbox {
    items: Vec<Item>,
}

impl Global for Inbox {}

impl Inbox {
    pub fn items(cx: &App) -> Vec<Item> {
        cx.try_global::<Self>()
            .map(|inbox| inbox.items.clone())
            .unwrap_or_default()
    }

    pub fn unread(cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|inbox| inbox.items.iter().any(|item| !item.read))
    }

    pub fn put(item: Item, cx: &mut App) {
        cx.update_default_global::<Self, _>(|inbox, _| inbox.upsert(item));
    }

    pub fn remove(id: &str, cx: &mut App) {
        cx.update_default_global::<Self, _>(|inbox, _| inbox.items.retain(|item| item.id != id));
    }

    pub fn sync(prefix: &str, items: Vec<Item>, cx: &mut App) {
        if Self::settled(prefix, &items, cx) {
            return;
        }

        cx.update_default_global::<Self, _>(|inbox, _| {
            inbox.items.retain(|item| {
                !item.id.starts_with(prefix) || items.iter().any(|kept| kept.id == item.id)
            });
            for item in items {
                inbox.upsert(item);
            }
        });
    }

    pub fn read_all(cx: &mut App) {
        cx.update_default_global::<Self, _>(|inbox, _| {
            for item in &mut inbox.items {
                item.read = true;
            }
        });
    }

    fn settled(prefix: &str, items: &[Item], cx: &App) -> bool {
        let known: Vec<&Item> = cx
            .try_global::<Self>()
            .map(|inbox| {
                let known = inbox.items.iter();
                known.filter(|item| item.id.starts_with(prefix)).collect()
            })
            .unwrap_or_default();

        // a failed item keeps its id while the job inside its retry closure changes
        known.len() == items.len()
            && items.iter().all(|item| {
                item.state != State::Failed && known.iter().any(|known| known.shows(item))
            })
    }

    fn upsert(&mut self, mut item: Item) {
        match self.items.iter_mut().find(|known| known.id == item.id) {
            Some(known) => {
                item.read = known.read && known.state == item.state;
                *known = item;
            }
            None => self.items.insert(0, item),
        }
    }
}

pub fn list(scope: &str, window: &mut Window, cx: &mut App) -> Div {
    let palette = Palette::of(cx);
    let items: Vec<(SharedString, Item)> = Inbox::items(cx)
        .into_iter()
        .map(|item| (item.id.clone(), item))
        .collect();
    if Inbox::unread(cx) {
        cx.defer(Inbox::read_all);
    }
    let empty = motion::presence(
        SharedString::from(format!("{scope}-empty")),
        items.is_empty().then_some(()),
        window,
        cx,
    );
    let phases = motion::presence_list(
        SharedString::from(format!("{scope}-items")),
        items,
        window,
        cx,
    );
    let rows = phases
        .iter()
        .map(|phase| {
            let body = entry(scope, &phase.value, &palette, window, cx);
            motion::edge(div().child(motion::row(phase, body))).into_any_element()
        })
        .collect::<Vec<_>>();

    v_flex().children(rows).child(motion::band(empty, |_| {
        div()
            .px_2()
            .py_3()
            .text_sm()
            .text_color(palette.muted)
            .child("No notifications")
            .into_any_element()
    }))
}

fn entry(
    scope: &str,
    item: &Item,
    palette: &Palette,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let key = |part: &str| SharedString::from(format!("{scope}/{part}/{}", item.id));
    let title = motion::band(
        motion::presence(key("title"), Some(item.title.clone()), window, cx),
        |title| div().text_sm().child(title.clone()).into_any_element(),
    );
    let tone = if item.state == State::Failed {
        palette.danger
    } else {
        palette.muted
    };
    let running = item.state == State::Running;
    let failed = item.state == State::Failed;
    let detail = motion::band(
        motion::presence_by(
            key("detail"),
            item.detail.clone().map(|text| (item.state, text)),
            window,
            cx,
        ),
        |text| {
            let line = div()
                .text_xs()
                .text_color(tone)
                .when(!failed, |line| line.truncate());
            let line = line.child(text.clone());
            if running {
                motion::pulse(key("busy"), line, window)
            } else {
                line.into_any_element()
            }
        },
    );
    let bar = motion::band(
        motion::presence(key("progress"), item.progress.map(|_| ()), window, cx),
        |_| progress(key("bar"), item.progress, palette, window, cx),
    );

    h_flex()
        .w_full()
        .gap_2p5()
        .px_2()
        .py_2()
        .items_center()
        .child(icon(&item.kind, palette, cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(title)
                .child(detail)
                .child(bar),
        )
        .child(side(&key("side"), item, window, cx))
        .into_any_element()
}

fn icon(kind: &Kind, palette: &Palette, cx: &App) -> AnyElement {
    let glyph = match kind {
        Kind::Agent(harness) => {
            return agents::avatar(harness, rems(1.5), palette).into_any_element();
        }
        Kind::App => IconName::ArrowDown,
        Kind::Model => IconName::AudioLines,
    };
    let accent = cx.theme().primary;

    div()
        .flex_none()
        .size(rems(1.5))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(accent.opacity(0.16))
        .text_color(accent.blend(palette.text.opacity(0.45)))
        .child(Icon::new(glyph).size_3p5())
        .into_any_element()
}

fn progress(
    id: SharedString,
    progress: Option<Progress>,
    palette: &Palette,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let fill = div().h_full().rounded_full().bg(cx.theme().primary);
    let bar = match progress {
        Some(Progress::Fraction(fraction)) => fill
            .with_spring(id, motion::spring(fraction.clamp(0., 1.)), |bar, width| {
                bar.w(relative(width.clamp(0., 1.)))
            })
            .into_any_element(),
        _ if cx.reduce_motion() => fill.w(relative(0.3)).into_any_element(),
        _ => motion::sweep(fill.absolute().w(relative(0.3)), window),
    };

    div()
        .pt_1p5()
        .child(
            div()
                .relative()
                .w_full()
                .h(px(4.))
                .rounded_full()
                .overflow_hidden()
                .bg(palette.border)
                .child(bar),
        )
        .into_any_element()
}

fn side(id: &SharedString, item: &Item, window: &mut Window, cx: &mut App) -> AnyElement {
    let key: Vec<&'static str> = item.actions.iter().map(|action| action.id).collect();
    let phases = motion::presence_by(
        id.clone(),
        Some((
            (key, item.dismissible),
            (item.actions.clone(), item.dismissible),
        )),
        window,
        cx,
    );
    let owner = item.id.clone();

    motion::slot(phases, move |(actions, dismissible)| {
        let button = |name: &str, glyph: IconName, tip: &'static str| {
            Button::new(SharedString::from(format!("{id}/{name}")))
                .ghost()
                .xsmall()
                .icon(Icon::new(glyph))
                .tooltip(tip)
                .cursor_pointer()
        };
        let owner = owner.clone();

        h_flex()
            .gap_0p5()
            .children(actions.iter().map(|action| {
                let run = action.run.clone();
                button(action.id, action.icon, action.label)
                    .on_click(move |_, window, cx| run(window, cx))
            }))
            .children(dismissible.then_some(()).map(|()| {
                button("dismiss", IconName::X, "Dismiss")
                    .on_click(move |_, _, cx| Inbox::remove(&owner, cx))
            }))
            .into_any_element()
    })
    .into_any_element()
}
