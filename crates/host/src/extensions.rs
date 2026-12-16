use std::path::{Path, PathBuf};

use agent_client_protocol::v1::schema::{
    EnvVariable, HttpHeader, McpServer, McpServerHttp, McpServerSse, McpServerStdio,
};
use atrix_client::extensions::{Extensions, Transport};
use atrix_client::{replica, vaults};

const STAGE: &str = "staged";

pub fn servers(dir: &Path, harness: &str, atrix: Option<McpServer>) -> Vec<McpServer> {
    let extensions = Extensions::load(dir);
    let atrix = atrix.filter(|_| extensions.atrix.admits(harness));
    let added = extensions
        .servers
        .into_iter()
        .filter(|server| server.enabled && server.scope.admits(harness))
        .map(|server| server_of(server.name, server.transport));
    let vaults = vaults::servers(&(replica::NOTES.root)(dir))
        .into_iter()
        .map(|(name, transport)| server_of(name, transport));

    atrix.into_iter().chain(added).chain(vaults).collect()
}

pub fn mount(dir: &Path, harness: &str) -> Vec<PathBuf> {
    let Some(found) = tackroom::harness(tackroom::split(harness).0) else {
        return Vec::new();
    };
    let mut skills = Extensions::load(dir).skills_for(dir, harness);
    skills.extend(vaults::skill_folders(&(replica::NOTES.root)(dir)));
    let stage = dir.join(STAGE).join(harness);

    match found.mount_skills(&skills, &stage) {
        Ok(directories) => directories,
        Err(error) => {
            log::warn!("cannot stage skills for {harness}: {error}");
            Vec::new()
        }
    }
}

fn server_of(name: String, transport: Transport) -> McpServer {
    match transport {
        Transport::Stdio { command, args, env } => McpServer::Stdio(
            McpServerStdio::new(name, command).args(args).env(
                env.into_iter()
                    .map(|(k, v)| EnvVariable::new(k, v))
                    .collect(),
            ),
        ),
        Transport::Http { url, headers } => {
            McpServer::Http(McpServerHttp::new(name, url).headers(headers_of(headers)))
        }
        Transport::Sse { url, headers } => {
            McpServer::Sse(McpServerSse::new(name, url).headers(headers_of(headers)))
        }
    }
}

fn headers_of(headers: Vec<(String, String)>) -> Vec<HttpHeader> {
    headers
        .into_iter()
        .map(|(name, value)| HttpHeader::new(name, value))
        .collect()
}
