use std::rc::Rc;

use atrix_client::Agent;
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, DismissEvent, Entity, SharedString, WeakEntity, Window, div, px, rems,
};

use super::MOBILE;
use crate::settings::Settings;
use crate::style::Palette;
use crate::{agents, motion};

const MENU_WIDTH: f32 = 264.;

#[derive(Clone, Copy, PartialEq)]
enum View {
    Main,
    Usage,
}

pub(super) fn build(
    menu: PopupMenu,
    agents: Rc<Vec<Agent>>,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let view = cx.new(|_| View::Main);
    cx.observe(&view, |_, _, cx| cx.notify()).detach();
    let popup = cx.entity().downgrade();

    menu.min_w(px(MENU_WIDTH)).item(
        PopupMenuItem::element(move |_, _| Profile {
            view: view.clone(),
            agents: agents.clone(),
            popup: popup.clone(),
        })
        .disabled(true),
    )
}

#[derive(IntoElement)]
struct Profile {
    view: Entity<View>,
    agents: Rc<Vec<Agent>>,
    popup: WeakEntity<PopupMenu>,
}

impl Profile {
    fn open(&self, view: View) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
        let state = self.view.clone();

        move |_, _, cx| {
            state.update(cx, |current, cx| {
                *current = view;
                cx.notify();
            });
        }
    }

    fn main(&self, palette: &Palette, window: &mut Window, cx: &mut App) -> AnyElement {
        let settings = Settings::get(cx);
        let blur = settings.share_blur;
        let lockable = settings.pin.is_some();
        let popup = self.popup.clone();

        let blur_row = entry("profile-blur", IconName::EyeOff, "Blur while sharing", cx)
            .child(Switch::new("profile-blur-switch").checked(blur))
            .cursor_pointer()
            .on_click(move |_, window, cx| {
                Settings::change(window, cx, |settings| {
                    settings.share_blur = !settings.share_blur;
                });
            });
        let blur = lit("profile-blur", blur_row, window, cx).into_any_element();
        let lock_row = entry("profile-lock", IconName::Lock, "Lock now", cx);
        let lock = if lockable {
            let row = lock_row.cursor_pointer().on_click(move |_, window, cx| {
                let _ = popup.update(cx, |_, cx| cx.emit(DismissEvent));
                crate::privacy::lock(window, cx);
            });
            lit("profile-lock", row, window, cx).into_any_element()
        } else {
            lock_row.opacity(0.5).into_any_element()
        };
        let usage_row = entry("profile-usage", IconName::Gauge, "Usage", cx)
            .child(
                Icon::new(IconName::ChevronRight)
                    .xsmall()
                    .text_color(palette.muted),
            )
            .cursor_pointer()
            .on_click(self.open(View::Usage));
        let usage = lit("profile-usage", usage_row, window, cx).into_any_element();

        v_flex()
            .w_full()
            .gap_y_0p5()
            .when(!MOBILE, |list| {
                list.child(blur).child(lock).child(divider(palette))
            })
            .child(usage)
            .into_any_element()
    }

    fn usage(&self, palette: &Palette, window: &mut Window, cx: &mut App) -> AnyElement {
        let back_row = entry("profile-back", IconName::ArrowLeft, "Back", cx)
            .cursor_pointer()
            .on_click(self.open(View::Main));
        let back = lit("profile-back", back_row, window, cx).into_any_element();
        let now = jiff::Timestamp::now().as_second();
        let metered: Vec<_> = self
            .agents
            .iter()
            .filter(|agent| !agent.limits.is_empty() || agent.spend.is_some())
            .collect();
        let empty = metered.is_empty().then(|| {
            div()
                .px_2()
                .py_1p5()
                .text_sm()
                .text_color(palette.muted)
                .child("No usage data")
        });
        let cards = metered.into_iter().map(|agent| {
            let harness = agent.harness.as_str();

            v_flex()
                .gap_1p5()
                .px_2()
                .py_1p5()
                .child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .child(agents::avatar(harness, rems(1.25), palette))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_semibold()
                                .text_color(palette.text)
                                .child(SharedString::from(agents::name(harness))),
                        )
                        .children((agent.plan.clone()).map(|tier| agents::plan(tier, palette, cx))),
                )
                .children(agent.limits.iter().map(|limit| {
                    let key = format!("profile/{harness}/{}", limit.label);
                    agents::meter(&key, limit, now, palette, window, cx)
                }))
                .children(
                    (agent.spend.as_ref()).map(|spent| {
                        agents::spend(&format!("profile/{harness}"), spent, now, palette)
                    }),
                )
        });

        v_flex()
            .w_full()
            .gap_y_0p5()
            .child(back)
            .child(divider(palette))
            .children(empty)
            .children(cards)
            .into_any_element()
    }
}

impl RenderOnce for Profile {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let current = *self.view.read(cx);
        let id = SharedString::from(format!("profile-view/{}", self.view.entity_id()));
        let views = motion::presence(id, Some(current), window, cx);

        div()
            .w(px(MENU_WIDTH - 8.))
            .mx(rems(-0.5))
            .text_color(palette.text)
            .child(motion::band(views, |view| match view {
                View::Main => self.main(&palette, window, cx),
                View::Usage => self.usage(&palette, window, cx),
            }))
    }
}

fn entry(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    cx: &App,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let palette = Palette::of(cx);
    let radius = cx.theme().radius.min(px(8.));

    h_flex()
        .id(id)
        .w_full()
        .gap_1()
        .px(rems(0.5))
        .h(rems(1.625))
        .rounded(radius)
        .text_sm()
        .child(Icon::new(icon).xsmall().text_color(palette.muted))
        .child(div().flex_1().min_w_0().truncate().child(label))
}

fn lit(
    id: &'static str,
    row: gpui_kit::Stateful<gpui_kit::Div>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let hover = Palette::of(cx).hover;
    let key = SharedString::from(format!("{id}/hover"));

    motion::hovered(key, row, window, cx, move |row, level| {
        row.bg(hover.opacity(level))
    })
}

fn divider(palette: &Palette) -> gpui_kit::Div {
    div()
        .my_0p5()
        .mx(rems(-0.25))
        .border_b(px(2.))
        .border_color(palette.border)
}
