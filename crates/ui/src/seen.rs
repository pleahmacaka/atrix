use std::collections::HashMap;
use std::path::PathBuf;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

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
    pub fn load(dir: Option<&PathBuf>) -> Self {
        let path = dir.map(|dir| dir.join("seen.json"));
        let mut seen: Self = path
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        seen.path = path;

        if seen.since.is_none() {
            seen.since = Some(Timestamp::now());
            seen.save();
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

    pub fn mark(&mut self, key: String) {
        self.sessions.insert(key, Timestamp::now());
        self.revision += 1;
        self.save();
    }

    pub fn pinned(&self) -> &[String] {
        &self.pinned
    }

    pub fn toggle_pin(&mut self, key: String) {
        if let Some(at) = self.pinned.iter().position(|pinned| *pinned == key) {
            self.pinned.remove(at);
        } else {
            self.pinned.push(key);
        }
        self.revision += 1;
        self.save();
    }

    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(path, serde_json::to_string(self).unwrap_or_default()));
        if let Err(error) = written {
            log::warn!("cannot save read state: {error}");
        }
    }
}
