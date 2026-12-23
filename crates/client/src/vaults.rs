use std::path::Path;

use anyhow::{Context as _, bail};

use crate::replica::{self, TRASH, top};

mod tools;

pub use tools::{Tools, has_servers, has_skills, servers, skill_folders};

pub const META: &str = "Vault";

pub const FIRST: &str = "Personal";

const SEED: &str = "2000-01-01T00:00:00Z";

#[derive(Debug, Clone, PartialEq)]
pub struct Vault {
    pub id: String,
    pub name: String,
    pub key: String,
    pub archived: bool,
    pub order: i64,
    pub description: String,
}

#[must_use]
pub fn id_for(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();

    format!("kg_vault_{slug}")
}

fn dirs(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut found: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .collect();
    found.sort();

    found
}

fn body(text: &str) -> String {
    let Some(rest) = text.strip_prefix("---") else {
        return text.trim().to_owned();
    };

    rest.split_once("\n---")
        .map_or("", |(_, body)| body)
        .trim()
        .to_owned()
}

#[must_use]
pub fn list(root: &Path) -> Vec<Vault> {
    let mut vaults: Vec<Vault> = std::fs::read_dir(root.join(META))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name().to_string_lossy().into_owned();
            if !file.ends_with(".md") || file.starts_with('.') {
                return None;
            }
            let text = std::fs::read_to_string(entry.path()).ok()?;
            let name = replica::field(&text, "vault").filter(|name| !name.is_empty())?;

            Some(Vault {
                id: replica::field(&text, "id").unwrap_or_else(|| id_for(&name)),
                key: format!("{META}/{file}"),
                archived: replica::field(&text, "archived").is_some_and(|flag| flag == "true"),
                order: replica::field(&text, "order")
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0),
                description: body(&text),
                name,
            })
        })
        .collect();
    vaults.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.name.cmp(&b.name)));
    vaults.dedup_by(|a, b| a.name == b.name);

    vaults
}

#[must_use]
pub fn find(root: &Path, name: &str) -> Option<Vault> {
    list(root).into_iter().find(|vault| vault.name == name)
}

pub fn guard(root: &Path, key: &str) -> anyhow::Result<()> {
    let name = top(key);
    if name.is_empty() {
        bail!("Notes live inside a vault. Choose a vault and try again.");
    }
    if find(root, name).is_some_and(|vault| vault.archived) {
        bail!("The vault {name} is archived. Unarchive it to edit its notes.");
    }

    Ok(())
}

#[must_use]
fn describe(name: &str, order: i64, at: &str) -> String {
    format!(
        "---\nid: {}\ntitle: {name}\nvault: {name}\narchived: false\norder: {order}\ncreated_at: {at}\nupdated_at: {at}\n---\n\n",
        id_for(name)
    )
}

fn deleted(root: &Path, name: &str) -> bool {
    replica::gone(root).contains_key(&id_for(name))
}

fn seed(root: &Path, name: &str, order: i64) -> anyhow::Result<()> {
    let path = root.join(META).join(format!("{name}.md"));
    if path.exists() {
        return Ok(());
    }
    let at = if deleted(root, name) {
        jiff::Timestamp::now().to_string()
    } else {
        SEED.to_owned()
    };

    replica::atomic(&path, &describe(name, order, &at)).context("cannot describe the vault")
}

pub fn ensure(root: &Path) -> anyhow::Result<()> {
    let known = list(root);
    let mut order = known.iter().map(|vault| vault.order).max().unwrap_or(0);

    for name in dirs(root) {
        if name == META || known.iter().any(|vault| vault.name == name) {
            continue;
        }
        if deleted(root, &name) && !replica::NOTES.alive(root, &name) {
            continue;
        }
        order += 1;
        seed(root, &name, order)?;
    }

    Ok(())
}

pub fn migrate(root: &Path) -> anyhow::Result<()> {
    if !root.exists() || root.join(META).exists() {
        return ensure(root);
    }
    let loose: Vec<_> = std::fs::read_dir(root)
        .context("cannot read the notes")?
        .flatten()
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .collect();
    let settled = loose
        .iter()
        .all(|entry| entry.file_name() == FIRST && entry.path().is_dir());
    if !settled {
        let staged = root.join(".migrating");
        std::fs::create_dir_all(&staged).context("cannot move the notes into a vault")?;
        for entry in loose {
            std::fs::rename(entry.path(), staged.join(entry.file_name()))
                .context("cannot move the notes into a vault")?;
        }
        std::fs::rename(&staged, root.join(FIRST)).context("cannot move the notes into a vault")?;
        for slot in std::fs::read_dir(root.join(TRASH))
            .into_iter()
            .flatten()
            .flatten()
        {
            let inner = slot.path().join(".migrating");
            let parts: Vec<_> = std::fs::read_dir(slot.path())
                .into_iter()
                .flatten()
                .flatten()
                .collect();
            std::fs::create_dir_all(&inner)?;
            for part in parts {
                std::fs::rename(part.path(), inner.join(part.file_name()))?;
            }
            std::fs::rename(&inner, slot.path().join(FIRST))?;
        }
    }
    std::fs::create_dir_all(root.join(FIRST)).context("cannot create the first vault")?;
    std::fs::create_dir_all(root.join(META)).context("cannot create the Vault vault")?;

    ensure(root)
}

fn line(text: &str, name: &str, value: &str) -> String {
    let mut done = false;
    let mut out: Vec<String> = Vec::new();
    let mut fence = 0;

    for line in text.lines() {
        if line.trim_end() == "---" {
            fence += 1;
            if fence == 2 && !done {
                out.push(format!("{name}: {value}"));
                done = true;
            }
        } else if fence == 1 && line.starts_with(&format!("{name}:")) {
            out.push(format!("{name}: {value}"));
            done = true;
            continue;
        }
        out.push(line.to_owned());
    }

    out.join("\n") + "\n"
}

pub fn set(
    root: &Path,
    name: &str,
    archived: Option<bool>,
    order: Option<i64>,
) -> anyhow::Result<()> {
    let vault =
        find(root, name).with_context(|| format!("The vault {name} has no description."))?;
    let path = root.join(&vault.key);
    let mut text = std::fs::read_to_string(&path).context("cannot read the vault")?;
    if let Some(archived) = archived {
        text = line(&text, "archived", &archived.to_string());
    }
    if let Some(order) = order {
        text = line(&text, "order", &order.to_string());
    }
    let at = jiff::Timestamp::now().to_string();
    text = line(&text, "updated_at", &at);

    std::fs::write(path, text).context("cannot save the vault")
}

pub fn rename(root: &Path, from: &str, to: &str) -> anyhow::Result<()> {
    let to = to.trim();
    if to.is_empty() || to.starts_with('.') || to.contains(['/', '\\', ':']) {
        bail!("Vault names cannot be empty or contain / \\ :. Choose another name.");
    }
    if from == META || to == META {
        bail!("The Vault vault keeps its name. Choose another vault.");
    }
    let vault =
        find(root, from).with_context(|| format!("The vault {from} has no description."))?;
    let (old, new) = (root.join(from), root.join(to));
    if old.exists() {
        if new.exists() && old.canonicalize().ok() != new.canonicalize().ok() {
            bail!("A vault named {to} already exists. Choose another name.");
        }
        std::fs::rename(old, new).context("cannot rename the vault")?;
    }
    let path = root.join(&vault.key);
    let mut text = std::fs::read_to_string(&path).context("cannot read the vault")?;
    text = line(&text, "vault", to);
    text = line(&text, "title", to);
    text = line(&text, "updated_at", &jiff::Timestamp::now().to_string());
    let target = root.join(META).join(format!("{to}.md"));
    std::fs::rename(path, &target).context("cannot save the vault")?;

    replica::atomic(&target, &text).context("cannot save the vault")
}

pub fn create(root: &Path, name: &str) -> anyhow::Result<()> {
    let name = name.trim();
    if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\', ':']) {
        bail!("Vault names cannot be empty or contain / \\ :. Choose another name.");
    }
    if root.join(name).exists() || find(root, name).is_some() {
        bail!("A vault named {name} already exists. Choose another name.");
    }
    let order = list(root)
        .iter()
        .map(|vault| vault.order)
        .max()
        .unwrap_or(0)
        + 1;
    std::fs::create_dir_all(root.join(name)).context("cannot create the vault")?;

    seed(root, name, order)
}
