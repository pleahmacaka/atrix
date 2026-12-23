use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use russh::ChannelMsg;
use russh::client::Msg;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedSender;

use crate::files::inside;
use crate::link::{Link, take_group};
use crate::{lock, quote};

const NOT_FOUND: i64 = -32004;

const INVALID: i64 = -32602;

const FAILED: i64 = -32603;

const UNKNOWN: i64 = -32601;

const WAIT_MAX: u64 = 30_000;

const RETAINED: usize = 8 << 20;

const KEPT: Duration = Duration::from_secs(5 * 60);

const ENCODED: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}');

type Answer = Result<Value, (i64, String)>;

pub struct Exec {
    link: Arc<Link>,
    standin: String,
    out: UnboundedSender<String>,
    processes: Arc<Mutex<HashMap<String, Arc<Process>>>>,
    opened: Mutex<HashMap<String, Vec<u8>>>,
}

struct Process {
    state: Mutex<State>,
    changed: Notify,
    input: russh::ChannelWriteHalf<Msg>,
}

#[derive(Default)]
struct State {
    chunks: VecDeque<(u64, &'static str, Vec<u8>)>,
    held: usize,
    seq: u64,
    exit: Option<i32>,
    closed: bool,
    group: Option<u32>,
}

impl Exec {
    pub(crate) fn new(link: Arc<Link>, standin: &str, out: UnboundedSender<String>) -> Self {
        let standin = standin.replace('\\', "/").trim_end_matches('/').to_owned();

        Self {
            link,
            standin,
            out,
            processes: Arc::default(),
            opened: Mutex::new(HashMap::new()),
        }
    }

    pub async fn answer(&self, text: &str) {
        let Ok(message) = serde_json::from_str::<Value>(text) else {
            return;
        };
        let Some(id) = message.get("id").cloned() else {
            return;
        };
        let method = message["method"].as_str().unwrap_or_default();
        let params = message.get("params").cloned().unwrap_or(Value::Null);

        let reply = match self.dispatch(method, &params).await {
            Ok(result) => json!({ "id": id, "result": result }),
            Err((code, message)) => {
                json!({ "id": id, "error": { "code": code, "message": message } })
            }
        };
        let _ = self.out.send(reply.to_string());
    }

    pub async fn close(&self) {
        let groups: Vec<u32> = lock(&self.processes)
            .values()
            .filter_map(|process| {
                let state = lock(&process.state);
                (!state.closed).then_some(state.group).flatten()
            })
            .collect();
        for group in groups {
            self.link.kill_group(group).await;
        }
    }

    async fn dispatch(&self, method: &str, params: &Value) -> Answer {
        match method {
            "initialize" => Ok(json!({
                "sessionId": uuid::Uuid::new_v4().to_string(),
                "environmentInfo": self.info(),
            })),
            "environment/info" => Ok(self.info()),
            "environment/status" => Ok(json!({ "status": "ready" })),
            "process/start" => self.start(params).await,
            "process/read" => self.read(params).await,
            "process/write" => self.write(params).await,
            "process/signal" => self.signal(params, false).await,
            "process/terminate" => self.signal(params, true).await,
            "fs/readFile" => {
                let bytes = self.read_file(&self.path(params, "path")?).await?;
                Ok(json!({ "dataBase64": STANDARD.encode(bytes) }))
            }
            "fs/writeFile" => self.write_file(params).await,
            "fs/createDirectory" => self.create_directory(params).await,
            "fs/getMetadata" => self.metadata(params).await,
            "fs/canonicalize" => {
                let path = self.path(params, "path")?;
                let real = self.link.sftp.canonicalize(path.as_str()).await;
                let real = real.map_err(|error| self.missing(&path, &error.to_string()))?;
                Ok(json!({ "path": self.uri(&real) }))
            }
            "fs/readDirectory" => self.read_directory(params).await,
            "fs/remove" => self.remove(params).await,
            "fs/copy" => self.copy(params).await,
            "fs/open" => self.open(params).await,
            "fs/readBlock" => self.read_block(params),
            "fs/close" => {
                lock(&self.opened).remove(params["handleId"].as_str().unwrap_or_default());
                Ok(json!({}))
            }
            other => Err((UNKNOWN, format!("{other} is not supported"))),
        }
    }

    fn info(&self) -> Value {
        let shell = &self.link.shell;
        let name = shell.rsplit('/').next().unwrap_or("sh");
        let temp = self.uri("/tmp");

        json!({
            "shell": { "name": name, "path": shell },
            "executorVersion": env!("CARGO_PKG_VERSION"),
            "cwd": self.uri(&self.link.root),
            "userHomeDir": self.uri(&self.link.home),
            "platformOs": self.link.system.split_whitespace().next().unwrap_or("linux").to_lowercase(),
            "temporaryDirectories": [temp],
            "tempDir": temp,
            "capabilities": {},
        })
    }

    fn path(&self, params: &Value, field: &str) -> Result<String, (i64, String)> {
        let uri = params[field]
            .as_str()
            .ok_or_else(|| (INVALID, format!("{field} is required")))?;
        let path = uri
            .strip_prefix("file://")
            .ok_or_else(|| (INVALID, format!("{uri} is not a file: URI")))?;
        let path = percent_decode_str(path).decode_utf8_lossy().into_owned();
        let drive = path.as_bytes().get(2) == Some(&b':')
            && path.as_bytes().get(1).is_some_and(u8::is_ascii_alphabetic);
        if !drive {
            return Ok(path);
        }

        let native = &path[1..];
        let standin = self.standin.to_ascii_lowercase();
        let lowered = native.to_ascii_lowercase();
        let rest = match lowered.strip_prefix(&standin) {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => &native[standin.len()..],
            _ => return Ok(native[2..].to_owned()),
        };

        Ok(format!("{}{rest}", self.link.root.trim_end_matches('/')))
    }

    fn uri(&self, remote: &str) -> String {
        let root = self.link.root.trim_end_matches('/');
        let path = if inside(root, remote) {
            format!("/{}{}", self.standin, &remote[root.len()..])
        } else {
            remote.to_owned()
        };

        format!("file://{}", utf8_percent_encode(&path, ENCODED))
    }

    fn missing(&self, path: &str, error: &str) -> (i64, String) {
        if error.to_ascii_lowercase().contains("no such file") {
            (NOT_FOUND, format!("{path} does not exist"))
        } else {
            (FAILED, format!("{path}: {error}"))
        }
    }

    async fn read_file(&self, path: &str) -> Result<Vec<u8>, (i64, String)> {
        self.link
            .sftp
            .read(path)
            .await
            .map_err(|error| self.missing(path, &error.to_string()))
    }

    async fn write_file(&self, params: &Value) -> Answer {
        let path = self.path(params, "path")?;
        let data = STANDARD
            .decode(params["dataBase64"].as_str().unwrap_or_default())
            .map_err(|error| (INVALID, format!("dataBase64 is not base64: {error}")))?;
        let existing = self.link.sftp.metadata(path.as_str()).await.ok();
        crate::files::save(&self.link, &path, &data, existing.as_ref())
            .await
            .map_err(|error| (FAILED, error))?;

        Ok(json!({}))
    }

    async fn create_directory(&self, params: &Value) -> Answer {
        let path = self.path(params, "path")?;
        if params["recursive"].as_bool().unwrap_or(false) {
            self.shell(&format!("mkdir -p -- {}", quote(&path))).await?;
        } else {
            self.link
                .sftp
                .create_dir(path.as_str())
                .await
                .map_err(|error| self.missing(&path, &error.to_string()))?;
        }

        Ok(json!({}))
    }

    async fn metadata(&self, params: &Value) -> Answer {
        let path = self.path(params, "path")?;
        let link = self.link.sftp.symlink_metadata(path.as_str()).await;
        let link = link.map_err(|error| self.missing(&path, &error.to_string()))?;
        let symlink = link.file_type().is_symlink();
        let meta = if symlink && params["followSymlinks"].as_bool().unwrap_or(true) {
            let followed = self.link.sftp.metadata(path.as_str()).await;
            followed.map_err(|error| self.missing(&path, &error.to_string()))?
        } else {
            link
        };
        let modified = i64::from(meta.mtime.unwrap_or_default()) * 1000;

        Ok(json!({
            "isDirectory": meta.is_dir(),
            "isFile": meta.is_regular(),
            "isSymlink": symlink,
            "size": meta.len(),
            "createdAtMs": modified,
            "modifiedAtMs": modified,
        }))
    }

    async fn read_directory(&self, params: &Value) -> Answer {
        let path = self.path(params, "path")?;
        let entries = self.link.sftp.read_dir(path.as_str()).await;
        let entries = entries.map_err(|error| self.missing(&path, &error.to_string()))?;
        let entries: Vec<Value> = entries
            .map(|entry| {
                let kind = entry.file_type();
                json!({
                    "fileName": entry.file_name(),
                    "isDirectory": kind.is_dir(),
                    "isFile": kind.is_file(),
                })
            })
            .collect();

        Ok(json!({ "entries": entries }))
    }

    async fn remove(&self, params: &Value) -> Answer {
        let path = self.path(params, "path")?;
        let flags = match (
            params["recursive"].as_bool().unwrap_or(false),
            params["force"].as_bool().unwrap_or(false),
        ) {
            (true, _) => "-rf",
            (false, true) => "-f",
            (false, false) => "",
        };
        let exists = self.link.sftp.symlink_metadata(path.as_str()).await.is_ok();
        if !exists && flags.is_empty() {
            return Err((NOT_FOUND, format!("{path} does not exist")));
        }
        self.shell(&format!(
            "if [ -d {0} ] && [ ! -L {0} ] && [ -z {1} ]; then rmdir -- {0}; else rm {1} -- {0}; fi",
            quote(&path),
            quote(flags)
        ))
        .await?;

        Ok(json!({}))
    }

    async fn copy(&self, params: &Value) -> Answer {
        let from = self.path(params, "sourcePath")?;
        let to = self.path(params, "destinationPath")?;
        let flag = if params["recursive"].as_bool().unwrap_or(false) {
            "-R"
        } else {
            ""
        };
        self.shell(&format!("cp {flag} -- {} {}", quote(&from), quote(&to)))
            .await?;

        Ok(json!({}))
    }

    async fn open(&self, params: &Value) -> Answer {
        let handle = params["handleId"].as_str().unwrap_or_default().to_owned();
        if params["mode"].as_str().is_some_and(|mode| mode != "read") {
            return Err((UNKNOWN, "only read handles are supported".to_owned()));
        }
        let bytes = self.read_file(&self.path(params, "path")?).await?;
        lock(&self.opened).insert(handle.clone(), bytes);

        Ok(json!({ "handleId": handle }))
    }

    fn read_block(&self, params: &Value) -> Answer {
        let opened = lock(&self.opened);
        let bytes = opened
            .get(params["handleId"].as_str().unwrap_or_default())
            .ok_or_else(|| (INVALID, "unknown handle".to_owned()))?;
        let offset = usize::try_from(params["offset"].as_u64().unwrap_or(0)).unwrap_or(usize::MAX);
        let len = usize::try_from(params["len"].as_u64().unwrap_or(0)).unwrap_or(usize::MAX);
        let start = offset.min(bytes.len());
        let end = start.saturating_add(len).min(bytes.len());

        Ok(json!({
            "chunk": STANDARD.encode(&bytes[start..end]),
            "eof": end == bytes.len(),
        }))
    }

    async fn shell(&self, script: &str) -> Result<(), (i64, String)> {
        let output = self
            .link
            .run(&format!("{script} 2>&1"), Duration::from_secs(60))
            .await
            .map_err(|error| (FAILED, format!("{error:#}")))?;
        match output.code {
            Some(0) => Ok(()),
            _ => {
                let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                Err(self.missing("", &text))
            }
        }
    }

    async fn start(&self, params: &Value) -> Answer {
        let id = params["processId"]
            .as_str()
            .ok_or_else(|| (INVALID, "processId is required".to_owned()))?
            .to_owned();
        let argv: Vec<String> = params["argv"]
            .as_array()
            .map(|argv| argv.iter().filter_map(Value::as_str).map(quote).collect())
            .unwrap_or_default();
        if argv.is_empty() {
            return Err((INVALID, "argv is empty".to_owned()));
        }
        let cwd = self.path(params, "cwd")?;
        let script = format!("cd {} || exit 127\nexec {}", quote(&cwd), argv.join(" "));

        let channel = self
            .link
            .process(&script)
            .await
            .map_err(|error| (FAILED, format!("cannot start the process: {error:#}")))?;
        if !params["pipeStdin"].as_bool().unwrap_or(false) {
            let _ = channel.eof().await;
        }
        let (mut output, input) = channel.split();
        let process = Arc::new(Process {
            state: Mutex::new(State::default()),
            changed: Notify::new(),
            input,
        });
        lock(&self.processes).insert(id.clone(), process.clone());

        let out = self.out.clone();
        let processes = self.processes.clone();
        tokio::spawn(async move {
            let mut header = Vec::new();
            let mut grouped = false;
            while let Some(message) = output.wait().await {
                let (stream, mut data) = match message {
                    ChannelMsg::Data { data } => ("stdout", data.to_vec()),
                    ChannelMsg::ExtendedData { data, .. } => ("stderr", data.to_vec()),
                    ChannelMsg::ExitStatus { exit_status } => {
                        let code = i32::try_from(exit_status).unwrap_or(-1);
                        process.event(&out, &id, "process/exited", Some(code));
                        continue;
                    }
                    ChannelMsg::ExitSignal { .. } => {
                        process.event(&out, &id, "process/exited", Some(-1));
                        continue;
                    }
                    _ => continue,
                };
                if stream == "stdout" && !grouped {
                    header.append(&mut data);
                    if !header.contains(&b'\n') {
                        continue;
                    }
                    grouped = true;
                    lock(&process.state).group = take_group(&mut header);
                    data = std::mem::take(&mut header);
                }
                if !data.is_empty() {
                    process.output(&out, &id, stream, data);
                }
            }
            if lock(&process.state).exit.is_none() {
                process.event(&out, &id, "process/exited", Some(-1));
            }
            process.event(&out, &id, "process/closed", None);
            drop(out);

            tokio::time::sleep(KEPT).await;
            lock(&processes).retain(|_, known| !Arc::ptr_eq(known, &process));
        });

        Ok(json!({ "processId": params["processId"], "sandboxType": "none" }))
    }

    fn process(&self, params: &Value) -> Option<Arc<Process>> {
        lock(&self.processes)
            .get(params["processId"].as_str().unwrap_or_default())
            .cloned()
    }

    async fn read(&self, params: &Value) -> Answer {
        let process = self
            .process(params)
            .ok_or_else(|| (INVALID, "unknown process".to_owned()))?;
        let after = params["afterSeq"].as_u64().unwrap_or(0);
        let limit = params["maxBytes"]
            .as_u64()
            .and_then(|limit| usize::try_from(limit).ok())
            .unwrap_or(usize::MAX);
        let wait = params["waitMs"].as_u64().unwrap_or(0).min(WAIT_MAX);

        let waiting = process.changed.notified();
        let idle = {
            let state = lock(&process.state);
            state.exit.is_none() && !state.chunks.iter().any(|chunk| chunk.0 > after)
        };
        if idle && wait > 0 {
            let _ = tokio::time::timeout(Duration::from_millis(wait), waiting).await;
        }

        let state = lock(&process.state);
        let mut size = 0;
        let mut chunks = Vec::new();
        for (seq, stream, data) in state.chunks.iter().filter(|chunk| chunk.0 > after) {
            if !chunks.is_empty() && size + data.len() > limit {
                break;
            }
            size += data.len();
            chunks.push(json!({ "seq": seq, "stream": stream, "chunk": STANDARD.encode(data) }));
        }
        let drained = chunks.len() == state.chunks.iter().filter(|chunk| chunk.0 > after).count();
        let next = chunks
            .last()
            .and_then(|chunk| chunk["seq"].as_u64())
            .map_or(state.seq + 1, |seq| seq + 1);

        Ok(json!({
            "chunks": chunks,
            "nextSeq": next,
            "exited": drained && state.exit.is_some(),
            "exitCode": state.exit.filter(|_| drained),
            "closed": drained && state.closed,
            "failure": null,
            "sandboxDenied": false,
        }))
    }

    async fn write(&self, params: &Value) -> Answer {
        let Some(process) = self.process(params) else {
            return Ok(json!({ "status": "unknownProcess" }));
        };
        let data = STANDARD
            .decode(params["chunk"].as_str().unwrap_or_default())
            .map_err(|error| (INVALID, format!("chunk is not base64: {error}")))?;
        let status = match process.input.data_bytes(data).await {
            Ok(()) => "accepted",
            Err(_) => "stdinClosed",
        };

        Ok(json!({ "status": status }))
    }

    async fn signal(&self, params: &Value, terminate: bool) -> Answer {
        let process = self
            .process(params)
            .ok_or_else(|| (INVALID, "unknown process".to_owned()))?;
        let (group, running) = {
            let state = lock(&process.state);
            (state.group, state.exit.is_none())
        };
        if let Some(group) = group.filter(|_| running) {
            if terminate {
                self.link.kill_group(group).await;
            } else {
                self.link.interrupt_group(group).await;
            }
        }

        Ok(if terminate {
            json!({ "running": running })
        } else {
            json!({})
        })
    }
}

impl Process {
    fn output(&self, out: &UnboundedSender<String>, id: &str, stream: &'static str, data: Vec<u8>) {
        let seq = {
            let mut state = lock(&self.state);
            state.seq += 1;
            let seq = state.seq;
            state.held += data.len();
            state.chunks.push_back((seq, stream, data.clone()));
            while state.held > RETAINED
                && let Some((_, _, old)) = state.chunks.pop_front()
            {
                state.held -= old.len();
            }
            seq
        };
        let params = json!({
            "processId": id,
            "seq": seq,
            "stream": stream,
            "chunk": STANDARD.encode(data),
        });
        let _ = out.send(json!({ "method": "process/output", "params": params }).to_string());
        self.changed.notify_waiters();
    }

    fn event(&self, out: &UnboundedSender<String>, id: &str, method: &str, exit: Option<i32>) {
        let seq = {
            let mut state = lock(&self.state);
            match exit {
                Some(_) if state.exit.is_some() => return,
                Some(code) => state.exit = Some(code),
                None => state.closed = true,
            }
            state.seq += 1;
            state.seq
        };
        let mut params = json!({ "processId": id, "seq": seq });
        if let Some(code) = exit {
            params["exitCode"] = json!(code);
        }
        let _ = out.send(json!({ "method": method, "params": params }).to_string());
        self.changed.notify_waiters();
    }
}
