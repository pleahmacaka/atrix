use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const FILE: &str = "extensions.json";

const SKILLS: &str = "skills";

pub const SKILL_FILE: &str = "SKILL.md";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scope {
    pub global: bool,
    pub harnesses: Vec<String>,
}

impl Default for Scope {
    fn default() -> Self {
        Scope {
            global: true,
            harnesses: Vec::new(),
        }
    }
}

impl Scope {
    pub fn admits(&self, harness: &str) -> bool {
        self.global || self.harnesses.iter().any(|chosen| chosen == harness)
    }

    pub fn toggle(&mut self, harness: &str) {
        match self.harnesses.iter().position(|chosen| chosen == harness) {
            Some(index) => {
                self.harnesses.remove(index);
            }
            None => self.harnesses.push(harness.to_owned()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Transport {
    Stdio {
        command: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
    },
    Http {
        url: String,
        headers: Vec<(String, String)>,
    },
    Sse {
        url: String,
        headers: Vec<(String, String)>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    pub name: String,
    pub enabled: bool,
    pub scope: Scope,
    pub transport: Transport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkillState {
    pub enabled: bool,
    pub scope: Scope,
}

impl Default for SkillState {
    fn default() -> Self {
        SkillState {
            enabled: true,
            scope: Scope::default(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Extensions {
    pub atrix: Scope,
    pub servers: Vec<Server>,
    pub skills: BTreeMap<String, SkillState>,
}

impl Extensions {
    pub fn load(dir: &Path) -> Self {
        std::fs::read_to_string(dir.join(FILE))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;

        std::fs::write(dir.join(FILE), text)
    }

    pub fn skill(&self, folder: &str) -> SkillState {
        self.skills.get(folder).cloned().unwrap_or_default()
    }

    pub fn skills_for(&self, dir: &Path, harness: &str) -> Vec<PathBuf> {
        skill_folders(dir)
            .into_iter()
            .filter(|path| {
                let state = self.skill(&folder_name(path));

                state.enabled && state.scope.admits(harness)
            })
            .collect()
    }
}

pub fn skills_dir(dir: &Path) -> PathBuf {
    dir.join(SKILLS)
}

pub fn skill_folders(dir: &Path) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = std::fs::read_dir(skills_dir(dir))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.join(SKILL_FILE).is_file())
        .collect();
    folders.sort();

    folders
}

pub fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}
