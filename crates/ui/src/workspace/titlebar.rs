use std::rc::Rc;

use atrix_client::Agent;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable, ThemeStyled, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, Window, div, px, rems};

use super::{MOBILE, Workspace, outdated};
use crate::pop::{self, Pop};
use crate::style::Palette;
use crate::{agents, motion, smooth};

const STACK: usize = 5;

impl Workspace {
    pub(super) fn render_title_bar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let present = !self.agents.is_empty() && self.remote.is_some();
        let stacks = motion::presence_by(
            "agents",
            present.then(|| ((), self.agents.clone())),
            window,
            cx,
        );
        let agents = motion::slot(stacks, |list| self.render_stack(list, window, cx));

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
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sidebar = !this.sidebar;
                                this.peek = false;
                                cx.notify();
                            })),
                    ),
                ),
            )
            .child(agents)
    }

    fn render_stack(
        &self,
        list: &Rc<Vec<Agent>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::of(cx);
        let avatars = motion::presence_list(
            "stack",
            list.iter()
                .take(STACK)
                .map(|agent| (agent.harness.clone(), agent.clone()))
                .collect(),
            window,
            cx,
        );
        let shown = avatars.iter().enumerate().map(|(n, phase)| {
            let agent = &phase.value;
            let summary = SharedString::from(agents::summary(agent));
            let avatar = div()
                .id("avatar")
                .rounded_full()
                .border_2()
                .border_color(palette.window)
                .child(agents::avatar(&agent.harness, rems(1.25), &palette))
                .tooltip(move |window, cx| Tooltip::new(summary.clone()).build(window, cx));

            motion::show(phase, avatar).when(n > 0, |avatar| avatar.ml(px(-6.)))
        });
        let more = list.len().saturating_sub(STACK);
        let more = motion::slot(
            motion::presence("stack-more", (more > 0).then_some(more), window, cx),
            |more| {
                div()
                    .ml_1()
                    .text_xs()
                    .text_color(palette.muted)
                    .child(SharedString::from(format!("+{more}")))
                    .into_any_element()
            },
        );
        let plan = list.iter().find_map(|agent| {
            let plan = agent.plan.clone()?;
            Some((
                plan.clone(),
                (plan, SharedString::from(agents::summary(agent))),
            ))
        });
        let plans = motion::presence_by("stack-plan", plan, window, cx);
        let label = (!plans.is_empty()).then(|| {
            motion::slot(plans, |(plan, summary)| {
                let summary = summary.clone();
                div()
                    .id("stack-plan")
                    .ml_1()
                    .child(agents::plan(plan.clone(), &palette, cx))
                    .tooltip(move |window, cx| Tooltip::new(summary.clone()).build(window, cx))
                    .into_any_element()
            })
        });
        let list = list.clone();
        let pending = !MOBILE && !self.outdated_rows(cx).is_empty();
        let dot = outdated::dot(pending, &palette, window, cx);
        let view = cx.entity().downgrade();

        h_flex()
            .pr_2()
            .child(
                div().occlude().child(Pop::new(
                    "agents",
                    Button::new("agents-trigger")
                        .ghost()
                        .small()
                        .cursor_pointer()
                        .child(h_flex().items_center().children(shown).child(more))
                        .children(label)
                        .child(dot),
                    pop::below,
                    move |_, window, cx| {
                        let palette = Palette::of(cx);
                        let rows = match view.upgrade() {
                            Some(workspace) if !MOBILE => workspace.read(cx).outdated_rows(cx),
                            _ => Vec::new(),
                        };
                        let tools = outdated::tools(&rows, &view, window, cx);
                        let side = |agent: &atrix_client::Agent,
                                    window: &mut Window,
                                    cx: &mut gpui_kit::App| {
                            outdated::side(&rows, agent, &view, window, cx)
                        };
                        let cards = agents::cards(
                            "popover-agent-cards",
                            &list,
                            &palette,
                            &side,
                            window,
                            cx,
                        );
                        let body = v_flex()
                            .id("agents-list")
                            .w(px(340.))
                            .max_h(px(520.))
                            .overflow_y_scroll()
                            .gap_2()
                            .children(cards);

                        v_flex()
                            .p_2()
                            .gap_1()
                            .popover_style(cx)
                            .child(tools)
                            .child(smooth::region("agents-scroll", body, window, cx))
                            .into_any_element()
                    },
                )),
            )
            .into_any_element()
    }
}
