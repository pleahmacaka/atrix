use std::collections::HashMap;
use std::path::{Path, PathBuf};

use acp_room::event::{Down, Event};
use agent_client_protocol::v1::schema::{
    AvailableCommand, AvailableCommandsUpdate, ConfigOptionUpdate, SessionConfigKind,
    SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOption,
    SessionConfigSelectOptions, SessionConfigValueId, SessionUpdate,
};
use serde::{Deserialize, Serialize};

use crate::claude::Ran;

const OFFERS: &str = "harness-options.json";

const KEPT: [SessionConfigOptionCategory; 2] = [
    SessionConfigOptionCategory::Model,
    SessionConfigOptionCategory::ThoughtLevel,
];

const TAGS: [&str; 2] = ["config_option_update", "available_commands_update"];

#[derive(Default, Serialize, Deserialize)]
struct Offer {
    options: Vec<SessionConfigOption>,
    commands: Vec<AvailableCommand>,
}

pub struct Chosen {
    path: PathBuf,
    sessions: HashMap<String, Vec<(String, String)>>,
    offers: HashMap<String, Offer>,
}

impl Chosen {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("session-options.json");
        let sessions = read(&path);
        let offers = read(&path.with_file_name(OFFERS));

        Self {
            path,
            sessions,
            offers,
        }
    }

    pub fn get(&self, harness: &str, id: &str) -> Vec<(String, String)> {
        self.sessions
            .get(&key(harness, id))
            .cloned()
            .unwrap_or_default()
    }

    pub fn options(&self, harness: &str) -> Option<Vec<SessionConfigOption>> {
        self.offers
            .get(harness)
            .map(|offer| offer.options.clone())
            .filter(|options| !options.is_empty())
    }

    pub fn observe(&mut self, harness: &str, id: &str, frame: &str) {
        if !TAGS.iter().any(|tag| frame.contains(tag)) {
            return;
        }
        let Ok(Down::Envelope(envelope)) = serde_json::from_str(frame) else {
            return;
        };
        let Event::AgentUpdate { update, .. } = envelope.event else {
            return;
        };
        let update = match update {
            SessionUpdate::ConfigOptionUpdate(update) => update,
            SessionUpdate::AvailableCommandsUpdate(update) => {
                let offer = self.offers.entry(harness.to_owned()).or_default();
                if offer.commands != update.available_commands {
                    offer.commands = update.available_commands;
                    self.save_offers();
                }
                return;
            }
            _ => return,
        };

        let options: Vec<_> = (update.config_options.iter())
            .filter(|option| lasting(option))
            .cloned()
            .collect();
        let offer = self.offers.entry(harness.to_owned()).or_default();
        if !options.is_empty() && offer.options != options {
            offer.options = options;
            self.save_offers();
        }

        let chosen = kept(&update.config_options);
        let key = key(harness, id);
        if chosen.is_empty() || self.sessions.get(&key) == Some(&chosen) {
            return;
        }
        self.sessions.insert(key, chosen);
        self.save();
    }

    pub fn offer(&self, harness: &str, id: &str, ran: Option<Ran>) -> Option<[SessionUpdate; 2]> {
        let options = self.chosen(harness, id, ran)?;
        let commands = self.offers.get(harness)?.commands.clone();

        Some([
            SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(options)),
            SessionUpdate::AvailableCommandsUpdate(AvailableCommandsUpdate::new(commands)),
        ])
    }

    pub fn chosen(
        &self,
        harness: &str,
        id: &str,
        ran: Option<Ran>,
    ) -> Option<Vec<SessionConfigOption>> {
        let offer = self.offers.get(harness)?;
        let guessed = ran.and_then(|ran| guess(&offer.options, &ran));
        let chosen = self.sessions.get(&key(harness, id)).or(guessed.as_ref())?;
        let mut options = offer.options.clone();
        options.retain(|option| chosen.iter().any(|(name, _)| *option.id.0 == **name));
        for (name, value) in chosen {
            let option = options.iter_mut().find(|option| *option.id.0 == **name)?;
            let SessionConfigKind::Select(select) = &mut option.kind else {
                return None;
            };
            let value = SessionConfigValueId::new(value.as_str());
            if !choices(&select.options)
                .iter()
                .any(|choice| choice.value == value)
            {
                return None;
            }
            select.current_value = value;
        }

        Some(options)
    }

    fn save(&self) {
        write(&self.path, &self.sessions);
    }

    fn save_offers(&self) {
        write(&self.path.with_file_name(OFFERS), &self.offers);
    }
}

fn guess(options: &[SessionConfigOption], ran: &Ran) -> Option<Vec<(String, String)>> {
    options
        .iter()
        .filter_map(|option| {
            let SessionConfigKind::Select(select) = &option.kind else {
                return None;
            };
            let choices = choices(&select.options);
            let value = if option.category == Some(SessionConfigOptionCategory::Model) {
                let named = choices.iter().find(|choice| {
                    choice.name == ran.model || choice.description.as_ref() == Some(&ran.model)
                });

                Some(named.map(|choice| choice.value.0.to_string()))
            } else {
                ran.effort.clone().map(Some)
            };

            value.map(|value| Some((option.id.0.to_string(), value?)))
        })
        .collect()
}

fn key(harness: &str, id: &str) -> String {
    format!("{harness}/{id}")
}

fn read<T: Default + serde::de::DeserializeOwned>(path: &Path) -> T {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write(path: &Path, value: &impl Serialize) {
    let written = serde_json::to_string(value)
        .map_err(std::io::Error::other)
        .and_then(|text| std::fs::write(path, text));
    if let Err(error) = written {
        log::warn!("cannot save session options: {error}");
    }
}

fn lasting(option: &SessionConfigOption) -> bool {
    option
        .category
        .as_ref()
        .is_some_and(|category| KEPT.contains(category))
}

fn choices(options: &SessionConfigSelectOptions) -> Vec<&SessionConfigSelectOption> {
    match options {
        SessionConfigSelectOptions::Ungrouped(options) => options.iter().collect(),
        SessionConfigSelectOptions::Grouped(groups) => {
            groups.iter().flat_map(|group| &group.options).collect()
        }
        _ => Vec::new(),
    }
}

fn kept(options: &[SessionConfigOption]) -> Vec<(String, String)> {
    options
        .iter()
        .filter(|option| lasting(option))
        .filter_map(|option| match &option.kind {
            SessionConfigKind::Select(select) => {
                Some((option.id.0.to_string(), select.current_value.0.to_string()))
            }
            _ => None,
        })
        .collect()
}
