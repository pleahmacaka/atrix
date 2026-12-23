use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, bail};
use russh::client::{self, Handle};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::AgentClient;
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect};
use russh_sftp::client::SftpSession;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::{Answers, Prompt, Workspace, lock, quote};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

const KILL_WAIT: Duration = Duration::from_secs(10);

// sshd closes stdin when the connection drops, so cat ends and the trap removes the cache even after a crash
const KEEPER: &str = r#"sh -c 'c=$(mktemp -d "${TMPDIR:-/tmp}/atrix.XXXXXXXX") || exit 1; trap "rm -rf -- \"\$c\"" EXIT; trap "exit 1" HUP INT TERM; mkdir -p "$c/cache" "$c/tmp"; printf "%s\n" "$c"; cat >/dev/null'"#;

const DEFAULT_KEYS: [&str; 3] = ["id_ed25519", "id_ecdsa", "id_rsa"];

pub type Keys = Mutex<HashMap<PathBuf, Arc<PrivateKey>>>;

pub type Trusted = Arc<Mutex<HashMap<String, String>>>;

pub struct Link {
    handle: Handle<Check>,
    jump: Option<Handle<Check>>,
    pub sftp: SftpSession,
    pub root: String,
    pub system: String,
    pub rg: bool,
    pub home: String,
    pub shell: String,
    cache: String,
    keeper: Option<russh::Channel<client::Msg>>,
    jobs: Mutex<HashMap<String, Arc<Mutex<Job>>>>,
}

#[derive(Default)]
pub struct Output {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub code: Option<u32>,
    pub timed_out: bool,
}

const UNREAD_MAX: usize = 1 << 20;

// a Glob lists up to 100000 paths, and Bash reads its exit code from the last line
const HEAD_MAX: usize = 32 << 20;

const TAIL_MAX: usize = 1 << 20;

#[derive(Default)]
pub struct Job {
    pub output: Vec<u8>,
    pub code: Option<u32>,
    pub signal: Option<String>,
    pub done: bool,
    group: Option<u32>,
}

impl Job {
    fn push(&mut self, data: &[u8]) {
        let room = UNREAD_MAX.saturating_sub(self.output.len());
        self.output.extend_from_slice(&data[..data.len().min(room)]);
    }
}

pub struct Check {
    host: String,
    port: u16,
    known_hosts: PathBuf,
    accept: Option<String>,
    learn: bool,
    trusted: Trusted,
    seen: Arc<Mutex<Option<Prompt>>>,
}

impl client::Handler for Check {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        offered: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = offered else {
            return Ok(false);
        };
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        let known =
            russh::keys::check_known_hosts_path(&self.host, self.port, key, &self.known_hosts);
        let trusted = lock(&self.trusted).get(&self.host) == Some(&fingerprint);

        match known {
            Ok(true) => Ok(true),
            Ok(false) if trusted => Ok(true),
            Ok(false) if self.accept.as_deref() == Some(fingerprint.as_str()) => {
                if self.learn {
                    russh::keys::known_hosts::learn_known_hosts_path(
                        &self.host,
                        self.port,
                        key,
                        &self.known_hosts,
                    )?;
                }
                lock(&self.trusted).insert(self.host.clone(), fingerprint);
                Ok(true)
            }
            Ok(false) => {
                *lock(&self.seen) = Some(Prompt::HostKey {
                    fingerprint,
                    changed: false,
                });
                Ok(false)
            }
            Err(russh::keys::Error::KeyChanged { .. }) => {
                *lock(&self.seen) = Some(Prompt::HostKey {
                    fingerprint,
                    changed: true,
                });
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    }
}

struct Resolved {
    host: String,
    user: String,
    port: u16,
    jump: Option<String>,
    identities: Vec<PathBuf>,
    known_hosts: PathBuf,
}

fn resolve(host: &str, user: &str, port: Option<u16>) -> Resolved {
    let config =
        russh_config::parse_home(host).unwrap_or_else(|_| russh_config::Config::default(host));
    let ssh = dirs::home_dir().unwrap_or_default().join(".ssh");
    let identities = config.host_config.identity_file.clone().unwrap_or_else(|| {
        DEFAULT_KEYS
            .iter()
            .map(|name| ssh.join(name))
            .filter(|path| path.is_file())
            .collect()
    });
    let user = Some(user.trim())
        .filter(|user| !user.is_empty())
        .map_or_else(|| config.user(), str::to_owned);
    let jump = config
        .host_config
        .proxy_jump
        .clone()
        .filter(|jump| !jump.eq_ignore_ascii_case("none"));

    Resolved {
        host: config.host().to_owned(),
        port: port.unwrap_or_else(|| config.port()),
        user,
        jump,
        identities,
        known_hosts: config
            .host_config
            .user_known_hosts_file
            .clone()
            .unwrap_or_else(|| ssh.join("known_hosts")),
    }
}

fn hop(jump: &str) -> anyhow::Result<Resolved> {
    anyhow::ensure!(
        !jump.contains(','),
        "{jump} has more than one jump host; Atrix supports one"
    );
    let (user, rest) = jump.rsplit_once('@').unwrap_or(("", jump));
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) => (
            host,
            Some(
                port.parse()
                    .with_context(|| format!("{port} is not a port number"))?,
            ),
        ),
        None => (rest, None),
    };

    Ok(resolve(host, user, port))
}

struct Opening<'a> {
    answers: &'a Answers,
    trusted: &'a Trusted,
    keys: &'a Keys,
}

impl Opening<'_> {
    async fn session(
        &self,
        resolved: &Resolved,
        via: Option<&Handle<Check>>,
    ) -> anyhow::Result<Result<Handle<Check>, Prompt>> {
        let seen = Arc::new(Mutex::new(None));
        let (accept, learn) = match &self.answers.trust {
            Some(trust) => (Some(trust.fingerprint.clone()), trust.always),
            None => (None, false),
        };
        let check = Check {
            host: resolved.host.clone(),
            port: resolved.port,
            known_hosts: resolved.known_hosts.clone(),
            accept,
            learn,
            trusted: self.trusted.clone(),
            seen: seen.clone(),
        };
        let config = Arc::new(client::Config {
            keepalive_interval: Some(Duration::from_secs(30)),
            ..client::Config::default()
        });

        let connecting = async {
            match via {
                Some(jump) => {
                    let tunnel = jump
                        .channel_open_direct_tcpip(
                            resolved.host.clone(),
                            u32::from(resolved.port),
                            "127.0.0.1",
                            0,
                        )
                        .await?;
                    client::connect_stream(config, tunnel.into_stream(), check).await
                }
                None => {
                    let address = (resolved.host.clone(), resolved.port);
                    client::connect(config, address, check).await
                }
            }
        };
        let connected = tokio::time::timeout(CONNECT_TIMEOUT, connecting)
            .await
            .with_context(|| format!("{} did not answer in time", resolved.host))?;
        let mut handle = match connected {
            Ok(handle) => handle,
            Err(error) => {
                if let Some(prompt) = lock(&seen).take() {
                    return Ok(Err(prompt));
                }
                return Err(anyhow::Error::new(error).context(format!(
                    "cannot connect to {}:{}",
                    resolved.host, resolved.port
                )));
            }
        };

        Ok(authenticate(&mut handle, resolved, self.answers, self.keys)
            .await?
            .map(|()| handle))
    }
}

impl Link {
    pub async fn open(
        target: &Workspace,
        answers: &Answers,
        trusted: &Trusted,
        keys: &Keys,
    ) -> anyhow::Result<Result<Self, Prompt>> {
        let resolved = resolve(&target.host, &target.user, target.port);
        let opening = Opening {
            answers,
            trusted,
            keys,
        };
        let jump = match Some(target.jump.trim())
            .filter(|jump| !jump.is_empty())
            .or(resolved.jump.as_deref())
        {
            Some(jump) => match opening.session(&hop(jump)?, None).await? {
                Ok(handle) => Some(handle),
                Err(prompt) => return Ok(Err(prompt)),
            },
            None => None,
        };
        let handle = match opening.session(&resolved, jump.as_ref()).await? {
            Ok(handle) => handle,
            Err(prompt) => return Ok(Err(prompt)),
        };

        let channel = handle.channel_open_session().await?;
        channel.request_subsystem(true, "sftp").await?;
        let sftp = SftpSession::new(channel.into_stream()).await?;

        let mut link = Self {
            handle,
            jump,
            sftp,
            root: target.root.clone(),
            system: String::new(),
            rg: false,
            home: String::new(),
            shell: String::new(),
            cache: String::new(),
            keeper: None,
            jobs: Mutex::new(HashMap::new()),
        };
        link.prepare().await?;

        Ok(Ok(link))
    }

    async fn prepare(&mut self) -> anyhow::Result<()> {
        let mut keeper = self.handle.channel_open_session().await?;
        keeper.exec(true, KEEPER).await?;
        let mut first = Vec::new();
        let _ = tokio::time::timeout(CONNECT_TIMEOUT, async {
            while !first.contains(&b'\n') {
                match keeper.wait().await {
                    Some(ChannelMsg::Data { data }) => first.extend_from_slice(&data),
                    Some(_) => {}
                    None => break,
                }
            }
        })
        .await;
        let cache = String::from_utf8_lossy(&first).trim().to_owned();
        anyhow::ensure!(
            cache.starts_with('/'),
            "cannot create a temporary folder on the host"
        );
        self.cache = cache;
        self.keeper = Some(keeper);

        let script = format!(
            "uname -srm\n\
             if command -v rg >/dev/null 2>&1; then echo rg; else echo -; fi\n\
             printf '%s\\n' \"$HOME\"\n\
             command -v bash || echo /bin/sh\n\
             cd {} 2>/dev/null && pwd -P || echo\n",
            quote(&self.root)
        );
        let output = self.raw(&script, CONNECT_TIMEOUT).await?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let mut lines = text.lines();
        self.system = lines.next().unwrap_or_default().trim().to_owned();
        self.rg = lines.next().is_some_and(|line| line.trim() == "rg");
        self.home = lines.next().unwrap_or_default().trim().to_owned();
        self.shell = lines.next().unwrap_or_default().trim().to_owned();
        let root = lines.next().unwrap_or_default().trim().to_owned();
        if root.is_empty() {
            self.close().await;
            bail!("{} is not a folder on the host", self.root);
        }
        self.root = root;

        Ok(())
    }

    fn environment(&self) -> String {
        let cache = quote(&self.cache);

        format!(
            "export XDG_CACHE_HOME={cache}/cache TMPDIR={cache}/tmp GIT_OPTIONAL_LOCKS=0 \
             GIT_TERMINAL_PROMPT=0 HISTFILE=/dev/null LESSHISTFILE=- PAGER=cat GIT_PAGER=cat \
             PYTHONDONTWRITEBYTECODE=1 TERM=dumb\n"
        )
    }

    async fn start(&self, script: &str) -> anyhow::Result<russh::Channel<client::Msg>> {
        let channel = self.handle.channel_open_session().await?;
        // the login shell may be fish or csh, so the script goes over stdin to a POSIX sh
        channel.exec(true, "sh -s").await?;
        channel.data_bytes(script.to_owned().into_bytes()).await?;
        channel.eof().await?;

        Ok(channel)
    }

    async fn raw(&self, script: &str, limit: Duration) -> anyhow::Result<Output> {
        let mut channel = self.start(&format!("{{\n{script}\n}}\n")).await?;
        let mut output = Output::default();
        let collected = tokio::time::timeout(limit, async {
            while let Some(message) = channel.wait().await {
                collect(&mut output, message);
            }
        })
        .await;
        output.timed_out = collected.is_err();

        Ok(output)
    }

    pub async fn run(&self, script: &str, limit: Duration) -> anyhow::Result<Output> {
        let wrapped = format!("{}{GROUP}\n{script}", self.environment());
        let mut output = self.raw(&wrapped, limit).await?;
        let group = take_group(&mut output.stdout);
        if output.timed_out
            && let Some(group) = group
        {
            self.kill_group(group).await;
        }

        Ok(output)
    }

    pub async fn spawn(&self, script: &str) -> anyhow::Result<String> {
        let wrapped = format!("{{\n{}{GROUP}\n{script}\n}}\n", self.environment());
        let mut channel = self.start(&wrapped).await?;
        let job = Arc::new(Mutex::new(Job::default()));
        let id = {
            let mut jobs = lock(&self.jobs);
            let id = format!("bash_{}", jobs.len() + 1);
            jobs.insert(id.clone(), job.clone());
            id
        };

        tokio::spawn(async move {
            let mut header = Vec::new();
            while let Some(message) = channel.wait().await {
                let mut job = lock(&job);
                match message {
                    ChannelMsg::Data { data } if job.group.is_none() => {
                        header.extend_from_slice(&data);
                        if header.contains(&b'\n') {
                            job.group = take_group(&mut header);
                            job.push(&header);
                        }
                    }
                    ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                        job.push(&data);
                    }
                    ChannelMsg::ExitStatus { exit_status } => job.code = Some(exit_status),
                    ChannelMsg::ExitSignal { signal_name, .. } => {
                        job.signal = Some(format!("{signal_name:?}"));
                    }
                    _ => {}
                }
            }
            lock(&job).done = true;
        });

        Ok(id)
    }

    pub fn job(&self, id: &str) -> Option<Arc<Mutex<Job>>> {
        lock(&self.jobs).get(id).cloned()
    }

    pub async fn kill(&self, id: &str) -> anyhow::Result<()> {
        let job = self
            .job(id)
            .with_context(|| format!("no shell is named {id}"))?;
        let group = lock(&job).group;
        if let Some(group) = group {
            self.kill_group(group).await;
        }

        Ok(())
    }

    pub(crate) async fn kill_group(&self, group: u32) {
        let script = format!(
            "kill -TERM -- -{group} 2>/dev/null; sleep 1; kill -KILL -- -{group} 2>/dev/null; true"
        );
        if let Err(error) = self.raw(&script, KILL_WAIT).await {
            log::warn!("cannot stop process group {group}: {error:#}");
        }
    }

    pub(crate) async fn interrupt_group(&self, group: u32) {
        let script = format!("kill -INT -- -{group} 2>/dev/null; true");
        if let Err(error) = self.raw(&script, KILL_WAIT).await {
            log::warn!("cannot interrupt process group {group}: {error:#}");
        }
    }

    pub(crate) async fn process(
        &self,
        script: &str,
    ) -> anyhow::Result<russh::Channel<client::Msg>> {
        let channel = self.handle.channel_open_session().await?;
        channel.exec(true, "sh -s").await?;
        // sh -s reads stdin one command at a time, so bytes after the final exec line reach the process
        let script = format!("{}{GROUP}\n{script}\n", self.environment());
        channel.data_bytes(script.into_bytes()).await?;

        Ok(channel)
    }

    pub async fn close(&self) {
        let running: Vec<u32> = lock(&self.jobs)
            .values()
            .filter_map(|job| {
                let job = lock(job);
                (!job.done).then_some(job.group).flatten()
            })
            .collect();
        for group in running {
            self.kill_group(group).await;
        }
        if let Some(keeper) = &self.keeper {
            let _ = keeper.eof().await;
        }
        if self.cache.starts_with('/') {
            let script = format!("rm -rf -- {}", quote(&self.cache));
            if let Err(error) = self.raw(&script, KILL_WAIT).await {
                log::warn!("cannot remove {}: {error:#}", self.cache);
            }
        }
        let _ = self.sftp.close().await;
        let _ = self
            .handle
            .disconnect(Disconnect::ByApplication, "", "en")
            .await;
        if let Some(jump) = &self.jump {
            let _ = jump.disconnect(Disconnect::ByApplication, "", "en").await;
        }
    }

    pub fn is_closed(&self) -> bool {
        self.handle.is_closed() || self.jump.as_ref().is_some_and(Handle::is_closed)
    }
}

const GROUP: &str =
    "g=$(ps -o pgid= -p $$ 2>/dev/null | tr -d ' '); printf '%s\\n' \"${g:-$$}\"; unset g";

fn collect(output: &mut Output, message: ChannelMsg) {
    match message {
        ChannelMsg::Data { data } => append(&mut output.stdout, &data),
        ChannelMsg::ExtendedData { data, .. } => append(&mut output.stderr, &data),
        ChannelMsg::ExitStatus { exit_status } => output.code = Some(exit_status),
        _ => {}
    }
}

fn append(kept: &mut Vec<u8>, data: &[u8]) {
    kept.extend_from_slice(data);
    if kept.len() > HEAD_MAX + 2 * TAIL_MAX {
        kept.drain(HEAD_MAX..kept.len() - TAIL_MAX);
    }
}

pub(crate) fn take_group(stdout: &mut Vec<u8>) -> Option<u32> {
    let end = stdout.iter().position(|byte| *byte == b'\n')?;
    let group = std::str::from_utf8(&stdout[..end])
        .ok()?
        .trim()
        .parse()
        .ok();
    stdout.drain(..=end);

    group
}

async fn authenticate(
    handle: &mut Handle<Check>,
    resolved: &Resolved,
    answers: &Answers,
    keys: &Keys,
) -> anyhow::Result<Result<(), Prompt>> {
    if agent(handle, &resolved.user).await {
        return Ok(Ok(()));
    }

    let mut locked = Vec::new();
    for path in &resolved.identities {
        let cached = lock(keys).get(path).cloned();
        let key = match cached {
            Some(key) => key,
            None => match russh::keys::load_secret_key(path, None) {
                Ok(key) => Arc::new(key),
                Err(russh::keys::Error::KeyIsEncrypted) => {
                    locked.push(path.clone());
                    continue;
                }
                Err(error) => {
                    log::warn!("cannot read {}: {error}", path.display());
                    continue;
                }
            },
        };
        if offer(handle, &resolved.user, key).await? {
            return Ok(Ok(()));
        }
    }

    for path in locked {
        let Some(passphrase) = answers.passphrase.as_deref() else {
            return Ok(Err(Prompt::Passphrase {
                key: shown(&path),
                wrong: false,
            }));
        };
        let Ok(key) = russh::keys::load_secret_key(&path, Some(passphrase)) else {
            return Ok(Err(Prompt::Passphrase {
                key: shown(&path),
                wrong: true,
            }));
        };
        let key = Arc::new(key);
        if offer(handle, &resolved.user, key.clone()).await? {
            lock(keys).insert(path, key);
            return Ok(Ok(()));
        }
    }

    bail!(
        "{}@{} refused every key from the SSH agent and {}",
        resolved.user,
        resolved.host,
        shown(&dirs::home_dir().unwrap_or_default().join(".ssh"))
    )
}

fn shown(path: &Path) -> String {
    path.display().to_string()
}

async fn offer(
    handle: &mut Handle<Check>,
    user: &str,
    key: Arc<PrivateKey>,
) -> anyhow::Result<bool> {
    let hash = rsa_hash(handle, key.public_key()).await;
    let result = handle
        .authenticate_publickey(user, PrivateKeyWithHashAlg::new(key, hash))
        .await?;

    Ok(result.success())
}

async fn rsa_hash(handle: &Handle<Check>, key: &PublicKey) -> Option<HashAlg> {
    if !key.algorithm().is_rsa() {
        return None;
    }

    handle
        .best_supported_rsa_hash()
        .await
        .ok()
        .flatten()
        .flatten()
}

async fn agent(handle: &mut Handle<Check>, user: &str) -> bool {
    #[cfg(windows)]
    {
        let pipe = std::env::var("SSH_AUTH_SOCK")
            .ok()
            .filter(|path| path.starts_with(r"\\.\pipe\"))
            .unwrap_or_else(|| r"\\.\pipe\openssh-ssh-agent".to_owned());
        if let Ok(client) = AgentClient::connect_named_pipe(&pipe).await
            && sign_with(handle, user, client).await
        {
            return true;
        }
        if let Ok(client) = AgentClient::connect_pageant().await
            && sign_with(handle, user, client).await
        {
            return true;
        }
    }
    #[cfg(unix)]
    if let Ok(client) = AgentClient::connect_env().await
        && sign_with(handle, user, client).await
    {
        return true;
    }

    false
}

async fn sign_with<S>(handle: &mut Handle<Check>, user: &str, mut client: AgentClient<S>) -> bool
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let Ok(identities) = client.request_identities().await else {
        return false;
    };

    for identity in identities {
        let AgentIdentity::PublicKey { key, .. } = identity else {
            continue;
        };
        let hash = rsa_hash(handle, &key).await;
        match handle
            .authenticate_publickey_with(user, key, hash, &mut client)
            .await
        {
            Ok(result) if result.success() => return true,
            Ok(_) => {}
            Err(error) => log::warn!("the SSH agent could not sign: {error}"),
        }
    }

    false
}
