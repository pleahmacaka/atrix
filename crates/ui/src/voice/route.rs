use std::collections::HashMap;
use std::time::{Duration, Instant};

use atrix_client::Remote;
use atrix_client::speech::Load;
use gpui_kit::{App, Global};

use super::listen::{Failure, Resolve, Target};
use crate::settings::Settings;

const PROBE: Duration = Duration::from_millis(1500);

const STALE: Duration = Duration::from_secs(10);

const GIB: f32 = (1u64 << 30) as f32;

#[derive(Default)]
struct Reach {
    remotes: Vec<Remote>,
    loads: HashMap<String, Load>,
    checked: Option<Instant>,
    shown: Outline,
}

type Outline = (Vec<String>, Option<String>);

impl Global for Reach {}

pub fn score(load: &Load, this: bool) -> Option<f32> {
    if !load.allowed {
        return None;
    }

    let idle = 1. - load.cpu.clamp(0., 1.);
    let memory = (load.free as f32 / GIB).min(4.) / 4.;
    let warm = if load.loaded { 1. } else { 0. };
    let busy = if this { 2.5 } else { 0. };

    Some(6. * idle + 2. * memory + warm - 5. * load.queue as f32 - busy)
}

pub fn choose<'a>(wanted: Option<&str>, loads: &'a [(Remote, Load)]) -> Option<&'a Remote> {
    let usable = loads.iter().filter(|(_, load)| load.allowed);

    match wanted {
        Some(wanted) => usable
            .map(|(remote, _)| remote)
            .find(|remote| remote.id.to_string() == wanted),
        None => usable
            .filter_map(|(remote, load)| Some((remote, score(load, remote.local.is_some())?)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(remote, _)| remote),
    }
}

pub async fn probe(remotes: Vec<Remote>) -> Vec<(Remote, Load)> {
    let asked = remotes.into_iter().map(|remote| async move {
        let load = tokio::time::timeout(PROBE, remote.speech()).await;
        match load {
            Ok(Ok(load)) => Some((remote, load)),
            _ => None,
        }
    });

    futures::future::join_all(asked)
        .await
        .into_iter()
        .flatten()
        .collect()
}

pub fn loads(cx: &App) -> Vec<(Remote, Load)> {
    let Some(reach) = cx.try_global::<Reach>() else {
        return Vec::new();
    };

    reach
        .remotes
        .iter()
        .filter_map(|remote| {
            Some((
                remote.clone(),
                reach.loads.get(&remote.id.to_string())?.clone(),
            ))
        })
        .collect()
}

fn outline(cx: &App) -> Outline {
    let loads = loads(cx);
    let allowed = (loads.iter())
        .filter(|(_, load)| load.allowed)
        .map(|(remote, _)| remote.id.to_string())
        .collect();

    (
        allowed,
        choose(None, &loads).map(|remote| remote.id.to_string()),
    )
}

pub fn remote_ready(cx: &App) -> bool {
    loads(cx)
        .iter()
        .any(|(remote, load)| remote.local.is_none() && load.allowed)
}

pub fn plan(cx: &App) -> Option<Resolve> {
    let local = super::selected(cx);
    if local.is_none() && !remote_ready(cx) {
        return None;
    }
    let remotes = (cx.try_global::<Reach>())
        .map(|reach| reach.remotes.clone())
        .unwrap_or_default();
    let wanted = Settings::get(cx).speech_device.clone();
    let runtime = cx.global::<crate::Runtime>().0.clone();

    Some(Box::new(move || {
        let loads = runtime.block_on(probe(remotes));
        let here = |(model, folder)| Target::Local(folder, model);

        match (choose(wanted.as_deref(), &loads), local) {
            (Some(remote), Some(local)) if remote.local.is_some() => Ok(here(local)),
            (Some(remote), _) => Ok(Target::Remote(remote.clone(), runtime)),
            (None, Some(local)) if wanted.is_none() => Ok(here(local)),
            (None, None) if wanted.is_none() => Err(Failure::Model),
            (None, _) => Err(Failure::Remote),
        }
    }))
}

pub fn track(remotes: Vec<Remote>, cx: &mut App) {
    let reach = cx.default_global::<Reach>();
    if reach.remotes != remotes {
        reach.remotes = remotes;
        reach.checked = None;
    }
    if Settings::get(cx).voice {
        refresh(cx);
    }
}

pub fn refresh(cx: &mut App) {
    let reach = cx.default_global::<Reach>();
    if reach
        .checked
        .is_some_and(|checked| checked.elapsed() < STALE)
    {
        return;
    }
    reach.checked = Some(Instant::now());
    let remotes = reach.remotes.clone();
    let probed = crate::spawn(cx, probe(remotes));

    cx.spawn(async move |cx| {
        let Ok(probed) = probed.await else {
            return;
        };
        cx.update(|cx| {
            let loads: HashMap<String, Load> = probed
                .into_iter()
                .map(|(remote, load)| (remote.id.to_string(), load))
                .collect();
            cx.default_global::<Reach>().loads = loads;
            let shown = outline(cx);
            let reach = cx.default_global::<Reach>();
            if reach.shown != shown {
                reach.shown = shown;
                cx.refresh_windows();
            }
        });
    })
    .detach();
}
