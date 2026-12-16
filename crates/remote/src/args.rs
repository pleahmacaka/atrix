use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Read {
    #[schemars(description = "Absolute path of the file on the remote machine.")]
    pub file_path: String,
    #[schemars(description = "Line number to start reading from, counting from 1.")]
    pub offset: Option<usize>,
    #[schemars(description = "Number of lines to read. Defaults to 2000.")]
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Write {
    #[schemars(description = "Absolute path of the file on the remote machine.")]
    pub file_path: String,
    #[schemars(description = "The full content to write.")]
    pub content: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Edit {
    #[schemars(description = "Absolute path of the file on the remote machine.")]
    pub file_path: String,
    #[schemars(description = "The exact text to replace.")]
    pub old_string: String,
    #[schemars(description = "The text to put in its place. Must differ from old_string.")]
    pub new_string: String,
    #[schemars(description = "Replace every occurrence of old_string. Defaults to false.")]
    #[serde(default)]
    pub replace_all: bool,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct List {
    #[schemars(description = "Absolute path of the folder on the remote machine.")]
    pub path: String,
    #[schemars(description = "Glob patterns of names to leave out.")]
    #[serde(default)]
    pub ignore: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Bash {
    #[schemars(description = "The command to run on the remote machine.")]
    pub command: String,
    #[schemars(description = "Timeout in milliseconds, at most 600000. Defaults to 120000.")]
    pub timeout: Option<u64>,
    #[schemars(description = "What the command does, in 5 to 10 words.")]
    pub description: Option<String>,
    #[schemars(
        description = "Run the command in the background and read its output later with BashOutput."
    )]
    #[serde(default)]
    pub run_in_background: bool,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct BashOutput {
    #[schemars(description = "The id of the background shell, from Bash.")]
    pub bash_id: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct KillShell {
    #[schemars(description = "The id of the background shell to stop.")]
    pub shell_id: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Grep {
    #[schemars(description = "Regular expression to search file contents for.")]
    pub pattern: String,
    #[schemars(description = "File or folder to search. Defaults to the project root.")]
    pub path: Option<String>,
    #[schemars(description = "Glob of files to search, like *.rs or *.{ts,tsx}.")]
    pub glob: Option<String>,
    #[schemars(
        description = "content shows matching lines, files_with_matches shows paths, count shows match counts. Defaults to files_with_matches."
    )]
    pub output_mode: Option<String>,
    #[schemars(description = "Case insensitive search.")]
    #[serde(rename = "-i", default)]
    pub insensitive: bool,
    #[schemars(description = "Show line numbers in content mode. Defaults to true.")]
    #[serde(rename = "-n")]
    pub numbers: Option<bool>,
    #[schemars(description = "Lines to show after each match in content mode.")]
    #[serde(rename = "-A")]
    pub after: Option<usize>,
    #[schemars(description = "Lines to show before each match in content mode.")]
    #[serde(rename = "-B")]
    pub before: Option<usize>,
    #[schemars(description = "Lines to show around each match in content mode.")]
    #[serde(rename = "-C")]
    pub context: Option<usize>,
    #[schemars(description = "File type, like rs, py or js.")]
    #[serde(rename = "type")]
    pub kind: Option<String>,
    #[schemars(description = "Return only the first N lines or entries.")]
    pub head_limit: Option<usize>,
    #[schemars(description = "Let patterns span lines; . also matches newlines.")]
    #[serde(default)]
    pub multiline: bool,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Glob {
    #[schemars(description = "Glob pattern, like **/*.rs or src/**/*.ts.")]
    pub pattern: String,
    #[schemars(description = "Folder to search in. Defaults to the project root.")]
    pub path: Option<String>,
}
