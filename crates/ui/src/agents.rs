use atrix_client::{Agent, Limit, Spend};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Icon, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, AnyElement, App, Div, ElementId, Hsla, Rems, SharedString, Window, div, px,
    relative, rems, rgb, svg,
};

use crate::assets::logo;
use crate::motion;
use crate::settings::Settings;
use crate::style::{self, Palette};

const DAY: i64 = 86_400;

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
    if let (base, Some(profile)) = atrix_client::split(harness) {
        return format!("{} {profile}", name(base));
    }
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
    let harness = atrix_client::split(harness).0;
    TINTS
        .iter()
        .find(|(id, _)| *id == harness)
        .map_or(palette.text, |(_, color)| rgb(*color).into())
}

pub fn glyph(harness: &str) -> Icon {
    logo(harness).map_or_else(|| Icon::new(IconName::Bot), |path| Icon::empty().path(path))
}

pub fn mark(harness: &str, palette: &Palette) -> Icon {
    glyph(harness)
        .size_4()
        .flex_none()
        .text_color(palette.muted)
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

pub fn meter(
    key: &str,
    limit: &Limit,
    now: i64,
    palette: &Palette,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let accent = cx.theme().primary;
    let reset = limit.resets_at.filter(|at| *at > now);
    let used = match (limit.resets_at, reset) {
        (Some(_), None) => 0.,
        _ => limit.used.clamp(0., 100.),
    };
    let clock = reset
        .zip(limit.minutes)
        .map(|(at, minutes)| {
            let span = minutes as i64 * 60;
            (span - (at - now), span, at)
        })
        .filter(|(elapsed, span, _)| *span > 0 && (0..=*span).contains(elapsed));

    let id = |part: &str| SharedString::from(format!("meter-{part}/{key}"));
    let marker = motion::presence_by(
        id("marker"),
        clock.map(|(elapsed, span, _)| ((), elapsed as f32 / span as f32)),
        window,
        cx,
    );
    let caption = motion::presence_by(id("caption"), clock.map(|_| ((), ())), window, cx);
    let elapsed = motion::presence(
        id("elapsed"),
        clock.map(|(elapsed, span, _)| progress(elapsed, span)),
        window,
        cx,
    );
    let resets = motion::presence(
        id("resets"),
        clock.and_then(|(_, _, at)| resets(at, now)),
        window,
        cx,
    );
    let mut texts = Some((elapsed, resets));
    let line = palette.text;

    v_flex()
        .text_xs()
        .text_color(palette.muted)
        .child(
            h_flex()
                .gap_3()
                .child(
                    div()
                        .w(rems(4.5))
                        .truncate()
                        .child(SharedString::from(limit.label.clone())),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .h(rems(0.25))
                        .rounded_full()
                        .bg(palette.border)
                        .child(div().h_full().rounded_full().bg(accent).with_spring(
                            id("fill"),
                            motion::spring(used / 100.),
                            |fill, level| fill.w(relative(level.clamp(0., 1.))),
                        ))
                        .children(marker.iter().map(|phase| {
                            div()
                                .absolute()
                                .top(rems(-0.25))
                                .ml(px(-1.))
                                .w(px(2.))
                                .h(rems(0.75))
                                .rounded_full()
                                .bg(line.opacity(0.75 * phase.level))
                                .with_spring(id("at"), motion::spring(phase.value), |mark, at| {
                                    mark.left(relative(at.clamp(0., 1.)))
                                })
                        })),
                )
                .child(div().w(rems(2.5)).text_right().with_spring(
                    id("percent"),
                    motion::spring(used),
                    |percent, level| {
                        let shown = level.clamp(0., 100.).round();
                        percent.child(SharedString::from(format!("{shown}%")))
                    },
                )),
        )
        .child(motion::band(caption, |_| {
            let Some((elapsed, resets)) = texts.take() else {
                return div().into_any_element();
            };
            let text = |text: &String| {
                div()
                    .w_full()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(text.clone()))
                    .into_any_element()
            };

            h_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .pt_1()
                .text_size(rems(0.6875))
                .child(motion::slot(elapsed, text).flex_1().min_w_0())
                .child(motion::slot(resets, text).flex_1().min_w_0().text_right())
                .into_any_element()
        }))
}

fn progress(elapsed: i64, span: i64) -> String {
    if span >= 2 * DAY {
        let days = (span + DAY / 2) / DAY;
        let day = (elapsed / DAY + 1).min(days);

        return format!("Now: day {day} of {days}");
    }

    format!("Now: {} of {}", lasting(elapsed), lasting(span))
}

fn resets(at: i64, now: i64) -> Option<String> {
    let left = at - now;
    if left < DAY {
        return Some(format!("Resets in {}", lasting(left.max(60))));
    }

    let local = jiff::Timestamp::from_second(at)
        .ok()?
        .to_zoned_datetime(jiff::tz::TimeZone::system());
    let format = if left < 7 * DAY {
        "%a %-I:%M %p"
    } else {
        "%b %-d"
    };

    Some(format!("Resets {}", local.strftime(format)))
}

fn lasting(seconds: i64) -> String {
    let hours = seconds / 3600;
    let minutes = seconds % 3600 / 60;

    match (hours, minutes) {
        (0, minutes) => format!("{minutes}m"),
        (hours, 0) => format!("{hours}h"),
        (hours, minutes) => format!("{hours}h {minutes}m"),
    }
}

pub fn spend(key: &str, spend: &Spend, now: i64, palette: &Palette) -> Div {
    let days = ((now - spend.since) as f64 / DAY as f64).round().max(1.);
    let id = |part: &str| SharedString::from(format!("spend-{part}/{key}"));

    h_flex()
        .gap_3()
        .text_xs()
        .text_color(palette.muted)
        .child(
            div()
                .w(rems(4.5))
                .truncate()
                .child(SharedString::from(format!("{days} days"))),
        )
        .child(div().flex_1().with_spring(
            id("tokens"),
            motion::spring(spend.tokens as f32),
            |tokens, level| tokens.child(SharedString::from(counted(level.max(0.)))),
        ))
        .child(div().text_right().with_spring(
            id("usd"),
            motion::spring(spend.usd as f32),
            |usd, level| usd.child(SharedString::from(format!("${:.2}", level.max(0.)))),
        ))
}

fn counted(tokens: f32) -> String {
    match tokens {
        1e6.. => format!("{:.1}M tokens", tokens / 1e6),
        1e3.. => format!("{:.1}K tokens", tokens / 1e3),
        _ => format!("{tokens:.0} tokens"),
    }
}

pub type Side<'a> = &'a dyn Fn(&Agent, &mut Window, &mut App) -> Option<AnyElement>;

pub fn cards(
    id: impl Into<ElementId>,
    list: &[Agent],
    palette: &Palette,
    side: Side,
    below: Side,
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
            let card = card(&phase.value, palette, side, window, cx).children(below(
                &phase.value,
                window,
                cx,
            ));
            motion::edge(div().child(motion::row(phase, card))).into_any_element()
        })
        .collect()
}

pub fn tag(version: &str) -> String {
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
    let usage = (!agent.limits.is_empty() || agent.spend.is_some())
        .then(|| ((), (agent.limits.clone(), agent.spend.clone())));
    let now = jiff::Timestamp::now().as_second();

    let key = |part: &str| SharedString::from(format!("agent-{part}/{harness}"));
    let version = motion::presence(key("version"), version, window, cx);
    let account = motion::presence(key("account"), account, window, cx);
    let usage = motion::presence_by(key("limits"), usage, window, cx);

    style::card(palette)
        .v_flex()
        .gap_3()
        .py_3()
        .child(
            h_flex()
                .gap_3()
                .child(avatar(harness, rems(2.), palette))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_medium().child(name(harness)))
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
        .when(!usage.is_empty(), |card| {
            card.child(motion::band(usage, |(limits, spent)| {
                v_flex()
                    .gap_1p5()
                    .children(limits.iter().map(|limit| {
                        let key = format!("{harness}/{}", limit.label);
                        meter(&key, limit, now, palette, window, cx)
                    }))
                    .children(
                        spent
                            .as_ref()
                            .map(|spent| spend(harness, spent, now, palette)),
                    )
                    .into_any_element()
            }))
        })
}
