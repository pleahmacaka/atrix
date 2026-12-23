use std::collections::HashMap;
use std::path::PathBuf;

use gpui_kit::App;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::{Profile, disk};

const KEPT: SignedDuration = SignedDuration::from_hours(90 * 24);

#[derive(Default, Serialize, Deserialize)]
pub struct Seen {
    since: Option<Timestamp>,
    sessions: HashMap<String, Timestamp>,
    #[serde(default)]
    pinned: Vec<String>,
    #[serde(skip)]
    path: Option<PathBuf>,
    #[serde(skip)]
    revision: u64,
}

impl Seen {
    pub fn load(cx: &App) -> Self {
        let dir = cx.global::<Profile>().data_dir.as_ref();
        let path = dir.map(|dir| dir.join("seen.json"));
        let mut seen: Self = path.as_deref().and_then(disk::read).unwrap_or_default();
        seen.path = path;

        let now = Timestamp::now();
        let oldest = now - KEPT;
        let fresh = seen.since.is_none();
        seen.since = Some(seen.since.map_or(now, |since| since.max(oldest)));
        seen.sessions.retain(|_, last| *last > oldest);
        if fresh {
            seen.save(cx);
        }

        seen
    }

    pub fn unread(&self, key: &str, updated_at: Option<&str>) -> bool {
        let Some(updated) = updated_at.and_then(|text| text.parse::<Timestamp>().ok()) else {
            return false;
        };

        self.sessions
            .get(key)
            .or(self.since.as_ref())
            .is_some_and(|last| updated > *last)
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn mark(&mut self, key: String, updated_at: Option<&str>, cx: &App) {
        if self.unread(&key, updated_at) {
            self.revision += 1;
        }
        self.sessions.insert(key, Timestamp::now());
        self.save(cx);
    }

    pub fn pinned(&self) -> &[String] {
        &self.pinned
    }

    pub fn toggle_pin(&mut self, key: String, cx: &App) {
        if let Some(at) = self.pinned.iter().position(|pinned| *pinned == key) {
            self.pinned.remove(at);
        } else {
            self.pinned.push(key);
        }
        self.revision += 1;
        self.save(cx);
    }

    fn save(&self, cx: &App) {
        if let Some(path) = &self.path {
            disk::later(path.clone(), self, cx);
        }
    }
}
