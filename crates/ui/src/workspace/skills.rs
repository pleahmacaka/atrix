use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use atrix_client::extensions::{SKILL_FILE, SkillState, folder_name, skill_folders, skills_dir};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, PathPromptOptions, Window};
use serde_json::{Map, Value};

use super::preferences::{failure, group};
use super::shelf::{self, Draft, Editor, Entry, Shelf, area, field, input};
use crate::menu;
use crate::style::Palette;
use crate::touch::Touch;

const FENCE: &str = "---\n";

const FENCE_END: &str = "\n---\n";

#[derive(Clone)]
struct Skill {
    folder: String,
    name: String,
    description: String,
}

#[derive(Clone)]
pub(super) struct Form {
    name: Entity<InputState>,
    description: Entity<InputState>,
    body: Entity<TextareaState>,
}

pub struct SkillsSettings {
    shelf: Shelf<Form>,
    skills: Vec<Skill>,
}

impl SkillsSettings {
    fn settle(&mut self, result: anyhow::Result<()>, cx: &mut Context<Self>) {
        self.shelf.settle(result);
        self.skills = scan(&self.shelf.dir);
        cx.notify();
    }

    fn write(
        &self,
        draft: &Draft<Form>,
        name: &str,
        description: &str,
        body: &str,
    ) -> anyhow::Result<()> {
        let root = skills_dir(&self.shelf.dir);
        let path = root.join(name);
        let (mut meta, _) = match draft.key.as_deref() {
            Some(folder) => {
                if folder != name {
                    fs::rename(root.join(folder), &path)
                        .context("Cannot rename the skill folder")?;
                }
                read(&path).unwrap_or_default()
            }
            None => {
                fs::create_dir_all(&path).context("Cannot create the skill folder")?;
                Default::default()
            }
        };
        meta.insert("name".to_owned(), Value::String(name.to_owned()));
        meta.insert(
            "description".to_owned(),
            Value::String(description.to_owned()),
        );
        let yaml = serde_saphyr::to_string(&meta).context("Cannot write the skill header")?;
        let yaml = if yaml.ends_with('\n') {
            yaml
        } else {
            format!("{yaml}\n")
        };

        fs::write(path.join(SKILL_FILE), format!("{FENCE}{yaml}---\n\n{body}"))
            .context("Cannot write SKILL.md")
    }

    fn import(&mut self, window: &Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Import skill".into()),
        });

        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(source) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let result = this.copy_in(&source);
                this.settle(result, cx);
            });
        })
        .detach();
    }

    fn copy_in(&mut self, source: &Path) -> anyhow::Result<()> {
        anyhow::ensure!(
            source.join(SKILL_FILE).is_file(),
            "{} has no SKILL.md. Pick a skill folder",
            source.display()
        );
        let folder = folder_name(source);
        let target = skills_dir(&self.shelf.dir).join(&folder);
        anyhow::ensure!(
            !target.exists(),
            "A skill named {folder} exists. Remove it first"
        );

        copy_dir(source, &target).context("Cannot copy the skill folder")?;
        self.shelf
            .extensions
            .skills
            .insert(folder, SkillState::default());

        Ok(())
    }
}

impl Editor for SkillsSettings {
    type Form = Form;

    const ID: &'static str = "skill";

    const SKILLS: bool = true;

    fn create(dir: PathBuf) -> Self {
        SkillsSettings {
            skills: scan(&dir),
            shelf: Shelf::new(dir),
        }
    }

    fn shelf(&self) -> &Shelf<Form> {
        &self.shelf
    }

    fn shelf_mut(&mut self) -> &mut Shelf<Form> {
        &mut self.shelf
    }

    fn toggle(&mut self, key: &str, on: bool, cx: &mut Context<Self>) {
        let mut state = self.shelf.extensions.skill(key);
        state.enabled = on;
        self.shelf.extensions.skills.insert(key.to_owned(), state);
        self.settle(Ok(()), cx);
    }

    fn edit(&mut self, key: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let (meta, body) = key
            .as_deref()
            .and_then(|folder| read(&skills_dir(&self.shelf.dir).join(folder)))
            .unwrap_or_default();
        let name = text_of(&meta, "name")
            .or_else(|| key.clone())
            .unwrap_or_default();
        let description = text_of(&meta, "description").unwrap_or_default();
        let scope = key
            .as_deref()
            .map(|folder| self.shelf.extensions.skill(folder).scope)
            .unwrap_or_default();
        let form = Form {
            name: cx.new(|cx| menu::field("skill-name", window, cx).default_value(name)),
            description: cx.new(|cx| menu::field("", window, cx).default_value(description)),
            body: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(6, 24)
                    .default_value(body)
            }),
        };

        self.shelf.open(key, scope, form);
        cx.notify();
    }

    fn delete(&mut self, key: &str, cx: &mut Context<Self>) {
        let result = fs::remove_dir_all(skills_dir(&self.shelf.dir).join(key))
            .context("Cannot remove the skill folder");
        self.shelf.extensions.skills.remove(key);
        self.settle(result, cx);
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.shelf.draft.clone() else {
            return;
        };
        let form = &draft.form;
        let name = slug(&form.name.read(cx).value());
        let description = form.description.read(cx).value().trim().to_owned();
        let body = form.body.read(cx).value().to_string();
        let error = if name.is_empty() {
            Some("Enter a name to save the skill.")
        } else if description.is_empty() {
            Some("Enter a description to save the skill.")
        } else if draft.key.as_deref() != Some(name.as_str())
            && skills_dir(&self.shelf.dir).join(&name).exists()
        {
            Some("This name is taken. Choose another name.")
        } else {
            None
        };
        if let Some(error) = error {
            self.shelf.error = Some(error.into());
            cx.notify();
            return;
        }

        let result = self.write(&draft, &name, &description, &body);
        if result.is_ok() {
            let skills = &mut self.shelf.extensions.skills;
            let mut state = draft
                .key
                .as_deref()
                .and_then(|folder| skills.remove(folder))
                .unwrap_or_default();
            state.scope = draft.scope;
            skills.insert(name, state);
            self.shelf.draft = None;
        }
        self.settle(result, cx);
    }

    fn fields(
        &self,
        draft: &Draft<Form>,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let form = &draft.form;

        v_flex()
            .gap_2()
            .child(field("Name", palette, input(&form.name, window, cx)))
            .child(field(
                "Description",
                palette,
                input(&form.description, window, cx),
            ))
            .child(field("Instructions", palette, area(&form.body)))
            .into_any_element()
    }
}

impl Render for SkillsSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let entries = self
            .skills
            .iter()
            .map(|skill| Entry {
                key: skill.folder.clone(),
                title: skill.name.clone(),
                summary: skill.description.clone(),
                enabled: self.shelf.extensions.skill(&skill.folder).enabled,
            })
            .collect();
        let controls = h_flex()
            .gap_1()
            .child(
                Button::new("skill-new")
                    .small()
                    .reach()
                    .ghost()
                    .icon(Icon::new(IconName::Plus))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.edit(None, window, cx))),
            )
            .child(
                Button::new("skill-import")
                    .small()
                    .ghost()
                    .icon(Icon::new(IconName::FolderInput))
                    .label("Import")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.import(window, cx))),
            );
        let body = shelf::list(
            self,
            entries,
            ("Add skill", controls.into_any_element()),
            &palette,
            window,
            cx,
        );
        let error = self.shelf.error.clone();

        v_flex()
            .child(group("skills", true, &palette, body, window, cx))
            .child(failure("skill-error", error, &palette, window, cx))
    }
}

fn scan(dir: &Path) -> Vec<Skill> {
    skill_folders(dir)
        .into_iter()
        .map(|path| {
            let folder = folder_name(&path);
            let (meta, _) = read(&path).unwrap_or_default();

            Skill {
                name: text_of(&meta, "name").unwrap_or_else(|| folder.clone()),
                description: text_of(&meta, "description").unwrap_or_default(),
                folder,
            }
        })
        .collect()
}

fn read(path: &Path) -> Option<(Map<String, Value>, String)> {
    let text = fs::read_to_string(path.join(SKILL_FILE))
        .ok()?
        .replace("\r\n", "\n");
    let Some(rest) = text.strip_prefix(FENCE) else {
        return Some((Map::new(), text));
    };
    let Some(end) = rest.find(FENCE_END) else {
        return Some((Map::new(), text.clone()));
    };
    let meta = serde_saphyr::from_str(&rest[..end]).unwrap_or_default();
    let body = rest[end + FENCE_END.len()..].trim_start_matches('\n');

    Some((meta, body.to_owned()))
}

fn text_of(meta: &Map<String, Value>, key: &str) -> Option<String> {
    meta.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn slug(name: &str) -> String {
    name.trim()
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;

    for entry in fs::read_dir(from)? {
        let path = entry?.path();
        let Some(name) = path.file_name() else {
            continue;
        };
        let target = to.join(name);

        if path.is_dir() {
            copy_dir(&path, &target)?;
        } else {
            fs::copy(&path, target)?;
        }
    }

    Ok(())
}
