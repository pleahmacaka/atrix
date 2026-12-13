use atrix_client::{Agent, Limit};
use gpui_kit::component::{ActiveTheme, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, AnyElement, App, Div, ElementId, Hsla, Rems, SharedString, Window, div, relative,
    rems, rgb, svg,
};

use crate::assets::logo;
use crate::motion;
use crate::settings::Settings;
use crate::style::Palette;

const TINTS: [(&str, u32); 3] = [
    ("claude-code", 0xd97757),
    ("gemini", 0x4f8df7),
    ("antigravity", 0x4f8df7),
];

const NAMES: [(&str, &str); 6] = [
    ("claude-code", "Claude Code"),
    ("codex", "Codex"),
    ("opencode", "OpenCode"),
    ("gemini", "Gemini CLI"),
    ("antigravity", "Antigravity"),
    ("pi", "Pi"),
];

pub fn name(harness: &str) -> String {
    if let Some((_, known)) = NAMES.iter().find(|(id, _)| *id == harness) {
        return (*known).to_owned();
    }

    harness
        .split('-')
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn tint(harness: &str, palette: &Palette) -> Hsla {
    TINTS
        .iter()
        .find(|(id, _)| *id == harness)
        .map_or(palette.text, |(_, color)| rgb(*color).into())
}

pub fn avatar(harness: &str, size: Rems, palette: &Palette) -> Div {
    let cell = div()
        .flex_none()
        .size(size)
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(palette.bubble)
        .text_color(tint(harness, palette));

    match logo(harness) {
        Some(path) => cell.child(
            svg()
                .path(path)
                .size(size * 0.58)
                .text_color(tint(harness, palette)),
        ),
        None => cell.text_xs().child(SharedString::from(
            harness
                .chars()
                .next()
                .map_or('?', |c| c.to_ascii_uppercase())
                .to_string(),
        )),
    }
}

pub fn summary(agent: &Agent) -> String {
    let title = name(&agent.harness);
    match (&agent.email, &agent.plan) {
        (Some(email), Some(plan)) => format!("{title}: {email} ({plan})"),
        (Some(email), None) => format!("{title}: {email}"),
        (None, Some(plan)) => format!("{title} ({plan})"),
        (None, None) => title,
    }
}

pub fn plan(text: impl Into<SharedString>, palette: &Palette, cx: &App) -> Div {
    let accent = cx.theme().primary;

    div()
        .flex_none()
        .px_1()
        .rounded_sm()
        .bg(accent.opacity(0.18))
        .text_color(accent.blend(palette.text.opacity(0.35)))
        .text_size(rems(0.625))
        .line_height(rems(0.875))
        .font_semibold()
        .child(text.into())
}

pub fn meter(key: &str, limit: &Limit, palette: &Palette, cx: &App) -> Div {
    let used = limit.used.clamp(0., 100.);
    let accent = cx.theme().primary;

    h_flex()
        .gap_3()
        .text_xs()
        .text_color(palette.muted)
        .child(
            div()
                .w(rems(4.5))
                .truncate()
                .child(SharedString::from(limit.label.clone())),
        )
        .child(
            div()
                .flex_1()
                .h(rems(0.25))
                .rounded_full()
                .bg(palette.border)
                .child(div().h_full().rounded_full().bg(accent).with_spring(
                    SharedString::from(format!("meter-fill/{key}")),
                    motion::spring(used / 100.),
                    |fill, level| fill.w(relative(level.clamp(0., 1.))),
                )),
        )
        .child(div().w(rems(2.5)).text_right().with_spring(
            SharedString::from(format!("meter-percent/{key}")),
            motion::spring(used),
            |percent, level| {
                let shown = level.clamp(0., 100.).round();
                percent.child(SharedString::from(format!("{shown}%")))
            },
        ))
}

pub type Side<'a> = &'a dyn Fn(&Agent, &mut Window, &mut App) -> Option<AnyElement>;

pub fn cards(
    id: impl Into<ElementId>,
    list: &[Agent],
    palette: &Palette,
    side: Side,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let items = list
        .iter()
        .map(|agent| (agent.harness.clone(), agent.clone()))
        .collect();

    motion::presence_list(id, items, window, cx)
        .iter()
        .map(|phase| {
            let card = card(&phase.value, palette, side, window, cx);
            motion::edge(div().child(motion::row(phase, card))).into_any_element()
        })
        .collect()
}

fn tag(version: &str) -> String {
    format!("v{}", version.trim_start_matches('v'))
}

fn card(agent: &Agent, palette: &Palette, side: Side, window: &mut Window, cx: &mut App) -> Div {
    let harness = agent.harness.as_str();
    let update = agent
        .update
        .as_ref()
        .filter(|update| Settings::get(cx).skipped.get(harness) != Some(*update));
    let version = agent.version.as_ref().map(|version| match update {
        Some(update) => format!("{} → {}", tag(version), tag(update)),
        None => tag(version),
    });
    let side = side(agent, window, cx);
    let account = (agent.email.is_some() || agent.plan.is_some())
        .then(|| (agent.email.clone(), agent.plan.clone()));
    let limits = (!agent.limits.is_empty()).then(|| ((), agent.limits.clone()));

    let key = |part: &str| SharedString::from(format!("agent-{part}/{harness}"));
    let version = motion::presence(key("version"), version, window, cx);
    let account = motion::presence(key("account"), account, window, cx);
    let limits = motion::presence_by(key("limits"), limits, window, cx);

    v_flex()
        .gap_3()
        .p_3()
        .rounded_xl()
        .border_1()
        .border_color(palette.border)
        .bg(palette.raised)
        .child(
            h_flex()
                .gap_3()
                .child(avatar(harness, rems(2.), palette))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_semibold().child(name(harness)))
                        .child(motion::slot(version, |version| {
                            div()
                                .text_xs()
                                .text_color(palette.muted)
                                .child(SharedString::from(version.clone()))
                                .into_any_element()
                        })),
                )
                .children(side),
        )
        .when(!account.is_empty(), |card| {
            card.child(motion::band(account, |(email, tier)| {
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .text_sm()
                    .children(
                        email.clone().map(|email| {
                            div().min_w_0().truncate().child(SharedString::from(email))
                        }),
                    )
                    .children(tier.clone().map(|tier| plan(tier, palette, cx)))
                    .into_any_element()
            }))
        })
        .when(!limits.is_empty(), |card| {
            card.child(motion::band(limits, |limits| {
                v_flex()
                    .gap_1p5()
                    .children(limits.iter().map(|limit| {
                        meter(&format!("{harness}/{}", limit.label), limit, palette, cx)
                    }))
                    .into_any_element()
            }))
        })
}
