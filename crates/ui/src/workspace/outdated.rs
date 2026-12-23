use std::rc::Rc;

use atrix_client::{Agent, Remote};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, Context, SharedString, WeakEntity, Window, div, px};

use super::{MOBILE, Workspace};
use crate::inbox::{Inbox, Item, Kind, Progress, State};
use crate::settings::Settings;
use crate::style::Palette;
use crate::touch::Touch;
use crate::{agents, motion, spawn};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Upkeep {
    Updating,
    Restarting,
    Failed,
}

#[derive(Clone, Copy)]
enum Job {
    Update,
    Restart,
}

#[derive(Clone, PartialEq)]
enum Offer {
    Update,
    Restart,
    Retry,
    Busy(Upkeep),
}

#[derive(Clone, PartialEq)]
pub(super) struct Row {
    harness: String,
    update: Option<String>,
    upkeep: Option<Upkeep>,
}

impl Row {
    pub(super) fn version(&self, agent: &Agent) -> Option<String> {
        let current = agents::tag(agent.version.as_deref()?);

        Some(match &self.update {
            Some(update) => format!("{current} → {}", agents::tag(update)),
            None => current,
        })
    }

    fn offer(&self) -> Offer {
        match (self.upkeep, &self.update) {
            (Some(Upkeep::Failed), _) => Offer::Retry,
            (Some(busy), _) => Offer::Busy(busy),
            (None, Some(_)) => Offer::Update,
            (None, None) => Offer::Restart,
        }
    }

    fn job(&self) -> Job {
        if self.update.is_some() {
            Job::Update
        } else {
            Job::Restart
        }
    }
}

impl Workspace {
    pub(super) fn outdated_rows(&self, cx: &App) -> Vec<Row> {
        if MOBILE {
            return Vec::new();
        }
        let skipped = &Settings::get(cx).skipped;

        self.agents
            .iter()
            .filter_map(|agent: &Agent| {
                let upkeep = self.upkeep.get(&agent.harness).copied();
                let update = agent
                    .update
                    .clone()
                    .filter(|update| skipped.get(&agent.harness) != Some(update));
                (update.is_some() || agent.stale || upkeep.is_some()).then(|| Row {
                    harness: agent.harness.clone(),
                    update,
                    upkeep,
                })
            })
            .collect()
    }

    fn run(&mut self, job: Job, harnesses: Vec<String>, cx: &mut Context<Self>) {
        let Some(remote) = self.devices.first().map(|device| device.remote.clone()) else {
            return;
        };

        for harness in harnesses {
            let busy = match job {
                Job::Update => Upkeep::Updating,
                Job::Restart => Upkeep::Restarting,
            };
            self.upkeep.insert(harness.clone(), busy);
            let done = spawn(cx, perform(remote.clone(), job, harness.clone()));
            cx.spawn(async move |this, cx| {
                let Ok(done) = done.await else {
                    return;
                };
                let _ = this.update(cx, |this, cx| {
                    match done {
                        Ok(agents) => {
                            this.agents = Rc::new(agents);
                            this.upkeep.remove(&harness);
                        }
                        Err(error) => {
                            log::warn!("cannot refresh {harness}: {error:#}");
                            this.upkeep.insert(harness, Upkeep::Failed);
                        }
                    }
                    this.sync_agent_inbox(cx);
                    cx.notify();
                });
            })
            .detach();
        }
        self.sync_agent_inbox(cx);
        cx.notify();
    }
}

async fn perform(remote: Remote, job: Job, harness: String) -> anyhow::Result<Vec<Agent>> {
    match job {
        Job::Update => remote.upgrade(&harness).await?,
        Job::Restart => remote.restart(&harness).await?,
    }

    remote.agents().await
}

pub(super) fn icon(id: SharedString, name: IconName, tip: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .xsmall()
        .reach()
        .icon(Icon::new(name))
        .tooltip(tip)
        .cursor_pointer()
}

pub(super) fn dot(
    pending: bool,
    palette: &Palette,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let dots = motion::presence("outdated-dot", pending.then_some(()), window, cx);

    motion::slot(dots, |()| {
        div()
            .absolute()
            .top(px(4.))
            .right(px(4.))
            .size(px(6.))
            .rounded_full()
            .bg(palette.unread)
            .into_any_element()
    })
    .into_any_element()
}

pub(super) fn tools(
    rows: &[Row],
    view: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let updatable: Vec<String> = rows
        .iter()
        .filter(|row| row.offer() == Offer::Update)
        .map(|row| row.harness.clone())
        .collect();
    let all = motion::presence(
        "update-all",
        (updatable.len() > 1).then_some(updatable),
        window,
        cx,
    );
    let refresh = view.clone();
    let update = view.clone();

    h_flex()
        .justify_end()
        .gap_0p5()
        .child(motion::slot(all, move |updatable| {
            let update = update.clone();
            let updatable = updatable.clone();
            icon("update-all".into(), IconName::ArrowUp, "Update all")
                .on_click(move |_, _, cx| {
                    let _ =
                        update.update(cx, |this, cx| this.run(Job::Update, updatable.clone(), cx));
                })
                .into_any_element()
        }))
        .child(
            icon("agents-refresh".into(), IconName::RefreshCw, "Refresh").on_click(
                move |_, _, cx| {
                    let _ = refresh.update(cx, |this, cx| this.load_agents(cx));
                },
            ),
        )
        .into_any_element()
}

pub(super) fn side(
    rows: &[Row],
    agent: &Agent,
    view: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let row = rows
        .iter()
        .find(|row| row.harness == agent.harness)
        .cloned();
    let phases = motion::presence(
        SharedString::from(format!("upkeep/{}", agent.harness)),
        row.as_ref().map(Row::offer),
        window,
        cx,
    );
    if phases.is_empty() {
        return None;
    }
    let palette = Palette::of(cx);
    let harness = agent.harness.clone();
    let skipped = view.clone();
    let view = view.clone();
    let act = move |job: Job| {
        let view = view.clone();
        let harness = harness.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| this.run(job, vec![harness.clone()], cx));
        }
    };
    let update = row.as_ref().and_then(|row| row.update.clone());
    let job = row.as_ref().map_or(Job::Restart, Row::job);
    let id = |name: &str| SharedString::from(format!("{name}/{}", agent.harness));
    let harness = agent.harness.clone();

    Some(
        motion::slot(phases, move |offer| match offer {
            Offer::Busy(busy) => {
                let text = match busy {
                    Upkeep::Restarting => "Restarting",
                    _ => "Updating",
                };
                let line = div().text_xs().text_color(palette.muted).child(text);

                motion::pulse(id("busy"), line, window)
            }
            Offer::Update => {
                let harness = harness.clone();
                let version = update.clone().unwrap_or_default();
                h_flex()
                    .gap_0p5()
                    .child(icon(id("skip"), IconName::CircleX, "Skip").on_click({
                        let skipped = skipped.clone();
                        move |_, _, cx| skip(&skipped, &harness, &version, cx)
                    }))
                    .child(
                        icon(id("update"), IconName::ArrowUp, "Update").on_click(act(Job::Update)),
                    )
                    .into_any_element()
            }
            Offer::Restart => icon(id("restart"), IconName::RotateCw, "Restart")
                .on_click(act(Job::Restart))
                .into_any_element(),
            Offer::Retry => h_flex()
                .gap_1()
                .items_center()
                .child(div().text_xs().text_color(palette.danger).child("Failed"))
                .child(icon(id("retry"), IconName::RotateCw, "Retry").on_click(act(job)))
                .into_any_element(),
        })
        .into_any_element(),
    )
}

impl Workspace {
    pub(super) fn sync_agent_inbox(&self, cx: &mut Context<Self>) {
        let rows = self.outdated_rows(cx);
        let view = cx.entity().downgrade();
        let items = self
            .agents
            .iter()
            .filter_map(|agent| {
                let row = rows.iter().find(|row| row.harness == agent.harness)?;
                Some(agent_item(agent, row, &view))
            })
            .collect();

        Inbox::sync("agent/", items, cx);
    }
}

fn agent_item(agent: &Agent, row: &Row, view: &WeakEntity<Workspace>) -> Item {
    let harness = agent.harness.clone();
    let act = |job: Job| {
        let view = view.clone();
        let harness = harness.clone();
        move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| this.run(job, vec![harness.clone()], cx));
        }
    };
    let item = |state: State| {
        let item = Item::new(
            format!("agent/{harness}"),
            Kind::Agent(harness.clone()),
            agents::name(&harness),
            state,
        );
        match row.version(agent) {
            Some(version) => item.detail(version),
            None => item,
        }
    };

    match row.offer() {
        Offer::Busy(_) => item(State::Running).progress(Progress::Indeterminate),
        Offer::Retry => item(State::Failed)
            .detail("Cannot refresh the agent, check the host and retry.")
            .action("retry", IconName::RotateCw, "Retry", act(row.job())),
        Offer::Update => {
            let (view, name) = (view.clone(), harness.clone());
            let version = row.update.clone().unwrap_or_default();
            item(State::Actionable)
                .action("skip", IconName::CircleX, "Skip", move |_, cx| {
                    skip(&view, &name, &version, cx);
                })
                .action("update", IconName::ArrowUp, "Update", act(Job::Update))
        }
        Offer::Restart => item(State::Actionable).action(
            "restart",
            IconName::RotateCw,
            "Restart",
            act(Job::Restart),
        ),
    }
}

fn skip(view: &WeakEntity<Workspace>, harness: &str, version: &str, cx: &mut App) {
    Settings::skip(harness, version, cx);
    let _ = view.update(cx, |_, cx| cx.notify());
}
