use atrix_client::Remote;
use atrix_client::remote::Call;
use atrix_remote::args;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use serde::Serialize;

#[derive(Clone)]
struct Tools {
    host: Remote,
    workspace: String,
    room: String,
    tools: ToolRouter<Self>,
}

pub async fn serve(port: u16, token: String) -> anyhow::Result<()> {
    let (host, _) = atrix_client::local(port, &token).await.map_err(|error| {
        anyhow::anyhow!("The Atrix host is not running ({error:#}); start Atrix and retry.")
    })?;
    let workspace = std::env::var("ATRIX_REMOTE")?;
    let room = std::env::var("ATRIX_ROOM")?;

    Tools {
        host,
        workspace,
        room,
        tools: Tools::tool_router(),
    }
    .serve(rmcp::transport::stdio())
    .await?
    .waiting()
    .await?;

    Ok(())
}

#[tool_router]
impl Tools {
    #[tool(
        name = "Read",
        description = "Read a file on the remote machine. Returns lines numbered from 1 like cat -n. Reads up to 2000 lines from offset; pass offset and limit for long files. Read a file before you Edit or Write it."
    )]
    async fn read(&self, Parameters(args): Parameters<args::Read>) -> Result<String, String> {
        self.call("Read", &args).await
    }

    #[tool(
        name = "Write",
        description = "Write a file on the remote machine, replacing it if it exists. Read an existing file first. Prefer Edit for changes to existing files."
    )]
    async fn write(&self, Parameters(args): Parameters<args::Write>) -> Result<String, String> {
        self.call("Write", &args).await
    }

    #[tool(
        name = "Edit",
        description = "Replace exact text in a file on the remote machine. Read the file first. old_string must match the file exactly, including indentation, and be unique unless replace_all is set."
    )]
    async fn edit(&self, Parameters(args): Parameters<args::Edit>) -> Result<String, String> {
        self.call("Edit", &args).await
    }

    #[tool(
        name = "Bash",
        description = "Run a shell command on the remote machine with sh. The working folder persists between calls and starts at the project root. Output over 30000 characters is cut. Use run_in_background for long-running commands, then BashOutput and KillShell. Prefer Read, Grep, Glob and LS over cat, grep, find and ls."
    )]
    async fn bash(&self, Parameters(args): Parameters<args::Bash>) -> Result<String, String> {
        self.call("Bash", &args).await
    }

    #[tool(
        name = "BashOutput",
        description = "Read new output from a background shell started by Bash, with its status."
    )]
    async fn bash_output(
        &self,
        Parameters(args): Parameters<args::BashOutput>,
    ) -> Result<String, String> {
        self.call("BashOutput", &args).await
    }

    #[tool(
        name = "KillShell",
        description = "Stop a background shell started by Bash."
    )]
    async fn kill_shell(
        &self,
        Parameters(args): Parameters<args::KillShell>,
    ) -> Result<String, String> {
        self.call("KillShell", &args).await
    }

    #[tool(
        name = "Grep",
        description = "Search file contents on the remote machine with a regular expression. Filter files with glob or type. output_mode content shows matching lines, files_with_matches shows paths, count shows counts."
    )]
    async fn grep(&self, Parameters(args): Parameters<args::Grep>) -> Result<String, String> {
        self.call("Grep", &args).await
    }

    #[tool(
        name = "Glob",
        description = "Find files on the remote machine by glob pattern, like **/*.rs. Returns absolute paths."
    )]
    async fn glob(&self, Parameters(args): Parameters<args::Glob>) -> Result<String, String> {
        self.call("Glob", &args).await
    }

    #[tool(
        name = "LS",
        description = "List a folder on the remote machine. Folders end with /."
    )]
    async fn list(&self, Parameters(args): Parameters<args::List>) -> Result<String, String> {
        self.call("LS", &args).await
    }
}

#[tool_handler(name = "remote", router = self.tools)]
impl ServerHandler for Tools {}

impl Tools {
    async fn call(&self, tool: &str, args: &impl Serialize) -> Result<String, String> {
        let call = Call {
            tool: tool.to_owned(),
            args: serde_json::to_value(args).map_err(|error| error.to_string())?,
        };

        self.host
            .remote_tool(&self.workspace, &self.room, &call)
            .await
            .map_err(|error| {
                format!(
                    "Cannot reach the Atrix host ({error:#}); make sure Atrix is running and retry."
                )
            })?
    }
}
