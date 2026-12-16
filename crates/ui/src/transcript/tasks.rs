use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use serde::Deserialize;
use serde_json::Value;

const SHELL: &str = "local_bash";

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: String,
    pub shell: bool,
    pub title: String,
    pub tool: Option<String>,
    pub output: Option<PathBuf>,
    pub since: Instant,
}

#[derive(Clone, Debug, Default)]
pub struct Tasks(BTreeMap<String, Task>);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Update {
    session_update: String,
    async_task_id: String,
    task_type: Option<String>,
    state: Option<String>,
    name: Option<String>,
    description: Option<String>,
    tool_call_id: Option<String>,
    output_file_path: Option<PathBuf>,
}

impl Tasks {
    pub fn apply(&mut self, value: &Value) {
        let Ok(update) = Update::deserialize(value) else {
            return;
        };

        match update.session_update.as_str() {
            "async_task_spawned" => {
                let shell = update.task_type.as_deref() == Some(SHELL);
                let title = update
                    .description
                    .or(update.name)
                    .unwrap_or_else(|| if shell { "Shell" } else { "Task" }.to_owned());
                self.0.insert(
                    update.async_task_id.clone(),
                    Task {
                        id: update.async_task_id,
                        shell,
                        title,
                        tool: update.tool_call_id,
                        output: update.output_file_path,
                        since: Instant::now(),
                    },
                );
            }
            "async_task_state_update"
                if !matches!(update.state.as_deref(), Some("running" | "paused")) =>
            {
                self.0.remove(&update.async_task_id);
            }
            "async_task_progress" | "async_task_state_update" => {
                let Some(task) = self.0.get_mut(&update.async_task_id) else {
                    return;
                };
                if let Some(description) = update.description {
                    task.title = description;
                }
                if let Some(tool) = update.tool_call_id {
                    task.tool = Some(tool);
                }
                if let Some(output) = update.output_file_path {
                    task.output = Some(output);
                }
            }
            _ => {}
        }
    }

    pub fn running(&self) -> impl Iterator<Item = &Task> {
        self.0.values()
    }

    pub fn label(&self) -> Option<String> {
        let shells = self.0.values().filter(|task| task.shell).count();
        let others = self.0.len() - shells;
        let count = |n: usize, one: &str| match n {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {one}s")),
        };
        let parts: Vec<String> = [count(shells, "shell"), count(others, "task")]
            .into_iter()
            .flatten()
            .collect();

        (!parts.is_empty()).then(|| format!("{} running", parts.join(", ")))
    }
}
