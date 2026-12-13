use atrix_client::Agent;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, ThemeStyled, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, SharedString, WeakEntity, Window, div, px, rems};

use super::upgrade::{self, Upgrade};
use super::{MOBILE, Workspace, outdated};
use crate::pop::{self, Pop};
use crate::style::Palette;
use crate::{agents, motion, smooth};

#[derive(Clone)]
enum Item {
    App(Upgrade),
    Agent(Agent),
}

impl Workspace {
    pub(super) fn render_title_bar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        TitleBar::new()
            .child(
                h_flex().pl_1().child(
                    div().occlude().child(
                        Button::new("toggle-sidebar")
                            .ghost()
                            .small()
                            .icon(Icon::new(IconName::PanelLeft))
                            .cursor_pointer()
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                this.hover_toggle(*hovered, cx);
                            }))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
                    ),
                ),
            )
            .child(self.render_inbox(window, cx))
    }

    fn inbox(&self, cx: &App) -> Vec<(SharedString, Item)> {
        let rows = if MOBILE {
            Vec::new()
        } else {
            self.outdated_rows(cx)
        };
        let app = self
            .upgrade
            .clone()
            .map(|upgrade| (SharedString::from("app"), Item::App(upgrade)));
        let agents = self
            .agents
            .iter()
            .filter(|agent| rows.iter().any(|row| row.harness() == agent.harness))
            .map(|agent| {
                (
                    SharedString::from(format!("agent/{}", agent.harness)),
                    Item::Agent(agent.clone()),
                )
            });

        app.into_iter().chain(agents).collect()
    }

    fn render_inbox(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::of(cx);
        let unread = !self.inbox(cx).is_empty();
        let dot = outdated::dot(unread, &palette, window, cx);
        let view = cx.entity().downgrade();

        h_flex()
            .pr_2()
            .child(
                div().occlude().child(Pop::new(
                    "inbox",
                    Button::new("inbox-trigger")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::Inbox))
                        .cursor_pointer()
                        .child(dot),
                    pop::below,
                    move |_, window, cx| render_list(&view, window, cx),
                )),
            )
            .into_any_element()
    }
}

fn render_list(view: &WeakEntity<Workspace>, window: &mut Window, cx: &mut App) -> AnyElement {
    let palette = Palette::of(cx);
    let surface = cx.theme().popover;
    let (items, rows) = match view.upgrade() {
        Some(workspace) if !MOBILE => {
            let workspace = workspace.read(cx);
            (workspace.inbox(cx), workspace.outdated_rows(cx))
        }
        Some(workspace) => (workspace.read(cx).inbox(cx), Vec::new()),
        None => (Vec::new(), Vec::new()),
    };
    let empty = motion::presence("inbox-empty", items.is_empty().then_some(()), window, cx);
    let phases = motion::presence_list("inbox-items", items, window, cx);

    let list = phases
        .iter()
        .map(|phase| {
            let body = match &phase.value {
                Item::App(state) => upgrade::item(state, view, &palette, window, cx),
                Item::Agent(agent) => agent_item(agent, &rows, view, &palette, window, cx),
            };
            motion::edge(div().child(motion::row(phase, body))).into_any_element()
        })
        .collect::<Vec<_>>();
    let body = v_flex()
        .id("inbox-list")
        .w(px(320.))
        .max_h(px(420.))
        .overflow_y_scroll()
        .children(list)
        .child(motion::band(empty, |_| {
            div()
                .px_2()
                .py_3()
                .text_sm()
                .text_color(palette.muted)
                .child("No notifications")
                .into_any_element()
        }));

    v_flex()
        .p_1()
        .popover_style(cx)
        .child(smooth::region("inbox-scroll", body, window, cx).surface(surface))
        .into_any_element()
}

fn agent_item(
    agent: &Agent,
    rows: &[outdated::Row],
    view: &WeakEntity<Workspace>,
    palette: &Palette,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let side = outdated::side(rows, agent, view, window, cx);
    let version = rows
        .iter()
        .find(|row| row.harness() == agent.harness)
        .and_then(|row| row.version(agent))
        .map(SharedString::from);
    let id = SharedString::from(format!("inbox-version/{}", agent.harness));

    entry(
        agents::avatar(&agent.harness, rems(1.5), palette).into_any_element(),
        SharedString::from(agents::name(&agent.harness)),
        detail(id, version, palette, window, cx),
        side,
    )
}

pub(super) fn detail(
    id: SharedString,
    text: Option<SharedString>,
    palette: &Palette,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let muted = palette.muted;

    motion::band(motion::presence(id, text, window, cx), |text| {
        div()
            .text_xs()
            .text_color(muted)
            .truncate()
            .child(text.clone())
            .into_any_element()
    })
    .into_any_element()
}

pub(super) fn entry(
    icon: AnyElement,
    title: SharedString,
    detail: AnyElement,
    side: Option<AnyElement>,
) -> AnyElement {
    h_flex()
        .w_full()
        .gap_2p5()
        .px_2()
        .py_2()
        .items_center()
        .child(icon)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().truncate().child(title))
                .child(detail),
        )
        .children(side)
        .into_any_element()
}
