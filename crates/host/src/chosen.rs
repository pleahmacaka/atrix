use std::collections::HashMap;
use std::path::{Path, PathBuf};

use acp_room::event::{Down, Event};
use agent_client_protocol::v1::schema::{
    SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory, SessionUpdate,
};

const KEPT: [SessionConfigOptionCategory; 2] = [
    SessionConfigOptionCategory::Model,
    SessionConfigOptionCategory::ThoughtLevel,
];

const TAG: &str = "config_option_update";

pub struct Chosen {
    path: PathBuf,
    sessions: HashMap<String, Vec<(String, String)>>,
}

impl Chosen {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("session-options.json");
        let sessions = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();

        Self { path, sessions }
    }

    pub fn get(&self, harness: &str, id: &str) -> Vec<(String, String)> {
        self.sessions
            .get(&key(harness, id))
            .cloned()
            .unwrap_or_default()
    }

    pub fn observe(&mut self, harness: &str, id: &str, frame: &str) {
        if !frame.contains(TAG) {
            return;
        }
        let Ok(Down::Envelope(envelope)) = serde_json::from_str(frame) else {
            return;
        };
        let Event::AgentUpdate {
            update: SessionUpdate::ConfigOptionUpdate(update),
            ..
        } = envelope.event
        else {
            return;
        };

        let chosen = kept(&update.config_options);
        let key = key(harness, id);
        if chosen.is_empty() || self.sessions.get(&key) == Some(&chosen) {
            return;
        }
        self.sessions.insert(key, chosen);
        self.save();
    }

    fn save(&self) {
        let written = serde_json::to_string(&self.sessions)
            .map_err(std::io::Error::other)
            .and_then(|text| std::fs::write(&self.path, text));
        if let Err(error) = written {
            log::warn!("cannot save session options: {error}");
        }
    }
}

fn key(harness: &str, id: &str) -> String {
    format!("{harness}/{id}")
}

fn kept(options: &[SessionConfigOption]) -> Vec<(String, String)> {
    options
        .iter()
        .filter(|option| {
            option
                .category
                .as_ref()
                .is_some_and(|category| KEPT.contains(category))
        })
        .filter_map(|option| match &option.kind {
            SessionConfigKind::Select(select) => {
                Some((option.id.0.to_string(), select.current_value.0.to_string()))
            }
            _ => None,
        })
        .collect()
}
