use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Vault, list};
use crate::extensions::{SKILL_FILE, Transport};
use crate::replica::{atomic, remote_folders};

const TOOLS: &str = ".tools.json";

const SKILLS: &str = ".skills";

const MCP: &str = ".mcp.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tools {
    pub skills: Vec<String>,
    pub mcp: Vec<String>,
}

impl Tools {
    pub fn load(root: &Path) -> Self {
        std::fs::read_to_string(root.join(TOOLS))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> anyhow::Result<()> {
        std::fs::create_dir_all(root)?;

        atomic(&root.join(TOOLS), &serde_json::to_string_pretty(self)?)
    }

    pub fn toggle(list: &mut Vec<String>, id: &str, on: bool) {
        list.retain(|known| known != id);
        if on {
            list.push(id.to_owned());
        }
    }
}

fn active(root: &Path, chosen: &[String]) -> Vec<Vault> {
    let remote = remote_folders(root);

    list(root)
        .into_iter()
        .filter(|vault| chosen.contains(&vault.id))
        .filter(|vault| !vault.archived && !remote.contains(&vault.name))
        .collect()
}

pub fn skill_folders(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for vault in active(root, &Tools::load(root).skills) {
        let entries = std::fs::read_dir(root.join(&vault.name).join(SKILLS));
        found.extend(
            (entries.into_iter().flatten().flatten())
                .map(|entry| entry.path())
                .filter(|path| path.join(SKILL_FILE).is_file()),
        );
    }
    found.sort();

    found
}

pub fn servers(root: &Path) -> Vec<(String, Transport)> {
    let mut found = Vec::new();
    for vault in active(root, &Tools::load(root).mcp) {
        let Ok(text) = std::fs::read_to_string(root.join(&vault.name).join(MCP)) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
            log::warn!("cannot read {MCP} of the vault {}", vault.name);
            continue;
        };
        let Some(listed) = parsed.get("mcpServers").and_then(Value::as_object) else {
            continue;
        };
        let prefix = slug(&vault.name);
        found.extend(listed.iter().filter_map(|(name, server)| {
            Some((format!("{prefix}-{}", slug(name)), transport(server)?))
        }));
    }

    found
}

pub fn has_skills(root: &Path, vault: &str) -> bool {
    root.join(vault).join(SKILLS).is_dir()
}

pub fn has_servers(root: &Path, vault: &str) -> bool {
    root.join(vault).join(MCP).is_file()
}

fn slug(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

fn pairs(value: Option<&Value>) -> Vec<(String, String)> {
    let Some(map) = value.and_then(Value::as_object) else {
        return Vec::new();
    };
    let sorted: BTreeMap<&String, &Value> = map.iter().collect();

    sorted
        .into_iter()
        .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
        .collect()
}

fn transport(server: &Value) -> Option<Transport> {
    let text = |key: &str| server.get(key).and_then(Value::as_str).map(str::to_owned);
    if let Some(command) = text("command") {
        let args = (server.get("args").and_then(Value::as_array))
            .map(|args| {
                args.iter()
                    .filter_map(|arg| arg.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();

        return Some(Transport::Stdio {
            command,
            args,
            env: pairs(server.get("env")),
        });
    }
    let url = text("url")?;
    let headers = pairs(server.get("headers"));

    Some(match text("type").as_deref() {
        Some("sse") => Transport::Sse { url, headers },
        _ => Transport::Http { url, headers },
    })
}
