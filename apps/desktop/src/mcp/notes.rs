use std::collections::BTreeMap;
use std::path::{Component, Path};
use std::sync::{Mutex, PoisonError};

use anyhow::{Context, bail};
use atrix_client::Remote;
use atrix_client::replica::{NOTES, Saved, hash, top};
use atrix_ui::notes::{self, Actor, Doc};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::schemars::{self, JsonSchema};
use rmcp::{tool, tool_router};
use serde::Deserialize;

use super::{Atrix, json};

#[derive(Deserialize, JsonSchema)]
struct NoteArgs {
    #[schemars(description = "Note id, like kg_01J...")]
    id: String,
}

#[derive(Deserialize, JsonSchema)]
struct LinkArgs {
    #[schemars(description = "Target note id.")]
    to: String,
    #[schemars(description = "Relation, like related, depends_on or part_of.")]
    rel: String,
}

#[derive(Deserialize, JsonSchema)]
struct WriteArgs {
    #[schemars(description = "Note id to update. Omit to create a note.")]
    id: Option<String>,
    #[schemars(description = "The version read_note returned. Required to update.")]
    version: Option<String>,
    #[schemars(
        description = "Folder for a new note, starting with the vault name, like Personal/Projects. Archived vaults refuse writes."
    )]
    folder: Option<String>,
    title: Option<String>,
    description: Option<String>,
    tags: Option<Vec<String>>,
    #[schemars(description = "Visibility scope. Defaults to network.")]
    scope: Option<String>,
    #[schemars(description = "Replaces every link of the note.")]
    links: Option<Vec<LinkArgs>>,
    #[schemars(description = "Markdown body. Mention notes as [[kg_ID|alias]].")]
    body: Option<String>,
}

#[tool_router(router = note_router, vis = "pub(super)")]
impl Atrix {
    #[tool(
        description = "List knowledge vaults with name, description from the Vault vault, archived flag and whether this device keeps the notes locally. Note folders start with the vault name, like Personal/Projects."
    )]
    async fn list_vaults(&self) -> Result<String, String> {
        let (vault, _) = self.vault().await?;
        let listed: Vec<_> = vault
            .vaults
            .iter()
            .map(|known| {
                serde_json::json!({
                    "name": known.name,
                    "description": known.description,
                    "archived": known.archived,
                    "local": !vault.remote.contains(&known.name),
                })
            })
            .collect();

        json(&listed)
    }

    #[tool(
        description = "List knowledge notes with id, title, vault, folder, description, tags and update time. Folders start with the vault name."
    )]
    async fn list_notes(&self) -> Result<String, String> {
        let (vault, _) = self.vault().await?;
        let listed: Vec<_> = vault
            .docs
            .iter()
            .map(|doc| {
                serde_json::json!({
                    "id": doc.id,
                    "title": doc.title,
                    "vault": top(&doc.key),
                    "folder": doc.folder(),
                    "description": doc.description,
                    "tags": doc.tags,
                    "updated": doc.updated,
                })
            })
            .collect();

        json(&listed)
    }

    #[tool(description = "Read a knowledge note with its properties, body and version.")]
    async fn read_note(&self, Parameters(args): Parameters<NoteArgs>) -> Result<String, String> {
        let (vault, _) = self.vault().await?;
        let doc = vault
            .docs
            .iter()
            .find(|doc| doc.id == args.id)
            .ok_or_else(|| {
                format!(
                    "No note has the id {}; call list_notes for the ids.",
                    args.id
                )
            })?;

        json(&describe(doc))
    }

    #[tool(
        description = "Create a note, or update one by id with the version from read_note. Only the given fields change."
    )]
    async fn write_note(&self, Parameters(args): Parameters<WriteArgs>) -> Result<String, String> {
        let actor = self.actor().await;
        let root = self.notes.clone();
        let (vault, holders) = self.vault().await?;
        let saved = match lent_target(&vault, &args) {
            Some(name) => {
                let holder =
                    (holders.get(&name).cloned().flatten()).ok_or_else(|| offline(&name))?;
                write_lent(&vault, &holder, args, &actor)
                    .await
                    .map_err(|error| format!("{error:#}"))?
            }
            None => tokio::task::spawn_blocking(move || write(&root, args, &actor))
                .await
                .map_err(|error| format!("The note could not be saved ({error}); try again."))?
                .map_err(|error| format!("{error:#}"))?,
        };

        json(&serde_json::json!({
            "id": saved.id,
            "version": hash(saved.raw()),
            "updated": saved.updated,
        }))
    }
}

impl Atrix {
    async fn vault(&self) -> Result<(notes::Vault, Holders), String> {
        let root = self.notes.clone();
        let mut vault = tokio::task::spawn_blocking(move || notes::load(&root))
            .await
            .map_err(|error| format!("The notes could not be read ({error}); try again."))?;
        if vault.remote.is_empty() {
            return Ok((vault, Holders::new()));
        }
        let peers = self.host.peers().await;
        let lent = NOTES
            .borrow(&peers, vault.remote.clone(), &BTreeMap::new())
            .await;
        vault
            .docs
            .extend((lent.texts.into_iter()).filter_map(|(key, text)| notes::borrowed(&key, text)));

        Ok((vault, lent.holders))
    }
}

type Holders = BTreeMap<String, Option<Remote>>;

fn offline(name: &str) -> String {
    format!("No device that keeps {name} is online. Turn on a device that keeps it and try again.")
}

fn lent_target(vault: &notes::Vault, args: &WriteArgs) -> Option<String> {
    let key = match &args.id {
        Some(id) => vault.docs.iter().find(|doc| &doc.id == id)?.key.clone(),
        None => format!(
            "{}/",
            args.folder
                .as_deref()
                .unwrap_or_default()
                .replace('\\', "/")
        ),
    };
    let name = top(&key);

    vault
        .remote
        .iter()
        .any(|known| known == name)
        .then(|| name.to_owned())
}

async fn write_lent(
    vault: &notes::Vault,
    holder: &Remote,
    args: WriteArgs,
    actor: &Actor,
) -> anyhow::Result<Doc> {
    let doc = match &args.id {
        Some(id) => {
            let doc = (vault.docs.iter())
                .find(|doc| &doc.id == id)
                .context("The note left its vault; call list_notes again.")?
                .clone();
            if args.version.as_deref() != Some(hash(doc.raw()).as_str()) {
                bail!("The note changed since it was read; read it again and retry.");
            }
            doc
        }
        None => {
            let folder = args
                .folder
                .as_deref()
                .unwrap_or_default()
                .replace('\\', "/");
            let title = args.title.as_deref().unwrap_or("Untitled");
            notes::draft(&folder, title, actor)?
        }
    };
    let fresh = args.id.is_none();
    let edit = edited(&doc, args);
    let text = notes::compose(&doc, edit, actor)?.unwrap_or_else(|| doc.raw().to_owned());
    let key = if fresh {
        NOTES.place(holder, &doc.key, &text).await?
    } else {
        match NOTES
            .send(holder, &doc.key, &text, &hash(doc.raw()), None)
            .await?
        {
            Saved::Done(key) => key,
            Saved::Conflict(_) => {
                bail!("The note changed since it was read; read it again and retry.")
            }
        }
    };

    notes::borrowed(&key, text).context("cannot read the saved note")
}

fn describe(doc: &Doc) -> serde_json::Value {
    serde_json::json!({
        "id": doc.id,
        "version": hash(doc.raw()),
        "folder": doc.folder(),
        "title": doc.title,
        "description": doc.description,
        "tags": doc.tags,
        "scope": doc.scope,
        "links": doc
            .links
            .iter()
            .map(|link| serde_json::json!({ "to": link.to, "rel": link.rel }))
            .collect::<Vec<_>>(),
        "created": doc.created,
        "updated": doc.updated,
        "created_by": doc.created_by.as_ref().map(Actor::to_value),
        "updated_by": doc.updated_by.as_ref().map(Actor::to_value),
        "body": doc.body,
    })
}

static WRITING: Mutex<()> = Mutex::new(());

fn write(root: &Path, args: WriteArgs, actor: &Actor) -> anyhow::Result<Doc> {
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let doc = match &args.id {
        Some(id) => {
            let doc = notes::load(root)
                .docs
                .into_iter()
                .find(|doc| &doc.id == id)
                .with_context(|| {
                    format!("No note has the id {id}; call list_notes for the ids.")
                })?;
            if args.version.as_deref() != Some(hash(doc.raw()).as_str()) {
                bail!("The note changed since it was read; read it again and retry.");
            }
            doc
        }
        None => {
            let folder = args.folder.as_deref().unwrap_or_default();
            let inside = Path::new(folder)
                .components()
                .all(|part| matches!(part, Component::Normal(_)));
            if !inside {
                bail!("The folder leaves the notes root; give it relative to the root, without ..");
            }
            let title = args.title.as_deref().unwrap_or("Untitled");
            notes::create(root, &folder.replace('\\', "/"), title, actor)?
        }
    };

    let edit = edited(&doc, args);

    notes::save(root, &doc, edit, actor)
}

fn edited(doc: &Doc, args: WriteArgs) -> notes::Edit {
    let mut edit = doc.edit();
    if let Some(title) = args.title {
        edit.title = title;
    }
    if let Some(description) = args.description {
        edit.description = description;
    }
    if let Some(tags) = args.tags {
        edit.tags = tags;
    }
    if let Some(scope) = args.scope {
        edit.scope = scope;
    }
    if let Some(links) = args.links {
        edit.links = links
            .into_iter()
            .map(|link| notes::Link {
                to: link.to,
                rel: link.rel,
            })
            .collect();
    }
    if let Some(body) = args.body {
        edit.body = body;
    }

    edit
}
