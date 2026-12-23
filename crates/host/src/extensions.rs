use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use agent_client_protocol::v1::schema::{
    EnvVariable, HttpHeader, McpServer, McpServerHttp, McpServerSse, McpServerStdio,
};
use atrix_client::extensions::{Extensions, Transport};
use atrix_client::{replica, vaults};

const STAGE: &str = "staged";

const OLD: &str = "staged.old";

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

pub fn clear_stages(dir: &Path) {
    let (stage, old) = (dir.join(STAGE), dir.join(OLD));
    let moved = std::fs::rename(&stage, &old).or_else(|_| {
        let _ = std::fs::remove_dir_all(&old);
        std::fs::rename(&stage, &old)
    });
    if let Err(error) = moved
        && error.kind() != ErrorKind::NotFound
    {
        log::warn!("cannot clear the old skill copies: {error}");
    }

    std::thread::spawn(move || std::fs::remove_dir_all(old));
}

pub fn mount(dir: &Path, harness: &str) -> Vec<PathBuf> {
    let Some(found) =
        tackroom::harness(tackroom::split(harness).0).filter(|found| found.takes_skills())
    else {
        return Vec::new();
    };
    let mut skills = Extensions::load(dir).skills_for(dir, harness);
    skills.extend(vaults::skill_folders(&(replica::NOTES.root)(dir)));
    if skills.is_empty() {
        return Vec::new();
    }

    // a running session reads its copy, so a change gets a new folder and never touches the old one
    let mut hasher = DefaultHasher::new();
    skills.iter().for_each(|skill| print(skill, &mut hasher));
    let shelf = dir.join(STAGE).join(harness);
    let stage = shelf.join(format!("{:016x}", hasher.finish()));
    if stage.is_dir() {
        return vec![stage];
    }

    let building = shelf.join(uuid::Uuid::new_v4().simple().to_string());
    if let Err(error) = found.mount_skills(&skills, &building) {
        log::warn!("cannot stage skills for {harness}: {error}");
        let _ = std::fs::remove_dir_all(&building);
        return Vec::new();
    }

    match std::fs::rename(&building, &stage) {
        Ok(()) => vec![stage],
        Err(_) => vec![building],
    }
}

fn print(path: &Path, hasher: &mut DefaultHasher) {
    path.hash(hasher);
    let Ok(meta) = path.metadata() else {
        return;
    };
    if !meta.is_dir() {
        meta.len().hash(hasher);
        meta.modified().ok().hash(hasher);
        return;
    }

    let mut inside: Vec<PathBuf> = std::fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    inside.sort();
    inside.iter().for_each(|path| print(path, hasher));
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
