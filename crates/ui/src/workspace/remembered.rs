use std::collections::BTreeMap;
use std::rc::Rc;

use atrix_client::{Agent, Member, Remote, SessionEntry};
use gpui_kit::App;

use super::devices::Listing;
use crate::{Profile, disk};

const FILE: &str = "sessions.json";

const DEVICES: &str = "members.json";

const AGENTS: &str = "agents.json";

pub(super) struct Remembered(BTreeMap<String, Rc<Vec<SessionEntry>>>);

pub(super) fn devices(cx: &App) -> Vec<Member> {
    let dir = cx.global::<Profile>().data_dir.as_ref();

    dir.and_then(|dir| disk::read(&dir.join(DEVICES)))
        .unwrap_or_default()
}

pub(super) fn keep_devices(members: &[Member], cx: &App) {
    if let Some(dir) = &cx.global::<Profile>().data_dir {
        disk::later(dir.join(DEVICES), &members, cx);
    }
}

pub(super) fn agents(remote: Option<&Remote>, cx: &App) -> Vec<Agent> {
    let dir = cx.global::<Profile>().data_dir.as_ref();
    let kept: Option<(String, Vec<Agent>)> = dir.and_then(|dir| disk::read(&dir.join(AGENTS)));

    kept.filter(|(id, _)| remote.is_some_and(|remote| remote.id.to_string() == *id))
        .map(|(_, agents)| agents)
        .unwrap_or_default()
        .into_iter()
        .map(|agent| Agent {
            update: None,
            stale: false,
            ..agent
        })
        .collect()
}

pub(super) fn keep_agents(id: &str, agents: &[Agent], cx: &App) {
    if let Some(dir) = &cx.global::<Profile>().data_dir {
        disk::later(dir.join(AGENTS), &(id, agents), cx);
    }
}

impl Remembered {
    pub fn load(cx: &App) -> Self {
        let dir = cx.global::<Profile>().data_dir.as_ref();
        let mut kept: BTreeMap<String, Vec<SessionEntry>> = dir
            .and_then(|dir| disk::read(&dir.join(FILE)))
            .unwrap_or_default();
        for entry in kept.values_mut().flatten() {
            entry.open = false;
            entry.live = false;
        }

        Self(
            kept.into_iter()
                .map(|(id, list)| (id, Rc::new(list)))
                .collect(),
        )
    }

    pub fn listing(&self, remote: &Remote) -> Listing {
        self.0
            .get(&remote.id.to_string())
            .map_or(Listing::Loading, |known| Listing::Ready(known.clone()))
    }

    pub fn keep(&mut self, remote: &Remote, sessions: &Rc<Vec<SessionEntry>>, cx: &App) {
        self.0.insert(remote.id.to_string(), sessions.clone());
        self.save(cx);
    }

    pub fn retain(&mut self, remotes: &[Remote], cx: &App) {
        let before = self.0.len();
        self.0
            .retain(|id, _| remotes.iter().any(|remote| remote.id.to_string() == *id));
        if self.0.len() != before {
            self.save(cx);
        }
    }

    fn save(&self, cx: &App) {
        if let Some(dir) = &cx.global::<Profile>().data_dir {
            let lists: BTreeMap<&str, &Vec<SessionEntry>> = (self.0.iter())
                .map(|(id, list)| (id.as_str(), list.as_ref()))
                .collect();
            disk::later(dir.join(FILE), &lists, cx);
        }
    }
}
