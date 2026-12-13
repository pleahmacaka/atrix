use std::path::{Component, Path};
use std::sync::{Mutex, PoisonError};

use anyhow::{Context, bail};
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
    #[schemars(description = "Folder for a new note, relative to the notes root.")]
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
        description = "List knowledge notes with id, title, folder, description, tags and update time."
    )]
    async fn list_notes(&self) -> Result<String, String> {
        let vault = self.vault().await?;
        let listed: Vec<_> = vault
            .docs
            .iter()
            .map(|doc| {
                serde_json::json!({
                    "id": doc.id,
                    "title": doc.title,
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
        let vault = self.vault().await?;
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
        let saved = tokio::task::spawn_blocking(move || write(&root, args, &actor))
            .await
            .map_err(|error| format!("The note could not be saved ({error}); try again."))?
            .map_err(|error| format!("{error:#}"))?;

        json(&serde_json::json!({
            "id": saved.id,
            "version": saved.version(),
            "updated": saved.updated,
        }))
    }
}

impl Atrix {
    async fn vault(&self) -> Result<notes::Vault, String> {
        let root = self.notes.clone();

        tokio::task::spawn_blocking(move || notes::load(&root))
            .await
            .map_err(|error| format!("The notes could not be read ({error}); try again."))
    }
}

fn describe(doc: &Doc) -> serde_json::Value {
    serde_json::json!({
        "id": doc.id,
        "version": doc.version(),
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
            if args.version.as_deref() != Some(doc.version().as_str()) {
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

    notes::save(root, &doc, edit, actor)
}
