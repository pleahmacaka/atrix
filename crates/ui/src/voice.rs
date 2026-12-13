use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, bail};
use serde::Deserialize;

const HUB: &str = "https://huggingface.co";

const DONE: &str = ".complete";

const CONNECT: Duration = Duration::from_secs(15);

const STALL: Duration = Duration::from_secs(30);

static SERIAL: AtomicU64 = AtomicU64::new(0);

pub struct Model {
    pub repo: &'static str,
    pub name: &'static str,
    pub size: &'static str,
}

pub const MODELS: [Model; 2] = [
    Model {
        repo: "CohereLabs/cohere-transcribe-2.0",
        name: "Cohere Transcribe 2",
        size: "4.3 GB",
    },
    Model {
        repo: "CohereLabs/cohere-transcribe-2.0-nano",
        name: "Cohere Transcribe 2 Nano",
        size: "916 MB",
    },
];

#[derive(Default)]
pub struct Fetch {
    serial: u64,
    done: AtomicU64,
    total: AtomicU64,
    finished: AtomicBool,
    cancelled: AtomicBool,
    failed: Mutex<Option<String>>,
}

impl Fetch {
    pub fn progress(&self) -> f32 {
        let total = self.total.load(Ordering::Relaxed);
        if total == 0 {
            return 0.;
        }

        self.done.load(Ordering::Relaxed) as f32 / total as f32
    }

    pub fn finished(&self) -> bool {
        self.finished.load(Ordering::Relaxed)
    }

    pub fn failed(&self) -> Option<String> {
        self.failed.lock().ok().and_then(|failed| failed.clone())
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[derive(Deserialize)]
struct Entry {
    #[serde(rename = "type")]
    kind: String,
    path: String,
    size: u64,
}

pub fn folder(data: &Path, model: &Model) -> PathBuf {
    let name = model.repo.rsplit('/').next().unwrap_or(model.repo);

    data.join("models").join(name)
}

pub fn installed(data: &Path, model: &Model) -> bool {
    folder(data, model).join(DONE).exists()
}

pub fn remove(data: &Path, model: &Model) -> anyhow::Result<()> {
    match fs::remove_dir_all(folder(data, model)) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

pub fn start(data: &Path, model: &'static Model) -> Arc<Fetch> {
    let fetch = Arc::new(Fetch {
        serial: SERIAL.fetch_add(1, Ordering::Relaxed),
        ..Fetch::default()
    });
    let dir = folder(data, model);
    let worker = fetch.clone();

    std::thread::spawn(move || {
        if let Err(error) = download(model.repo, &dir, &worker) {
            log::warn!("cannot download {}: {error:#}", model.repo);
            if let Ok(mut failed) = worker.failed.lock() {
                *failed = Some(error.to_string());
            }
        }
        worker.finished.store(true, Ordering::Relaxed);
    });

    fetch
}

fn wanted(entry: &Entry) -> bool {
    entry.kind == "file"
        && !entry.path.starts_with("assets/")
        && !entry.path.starts_with("tests/")
        && entry.path != "README.md"
        && entry.path != ".gitattributes"
}

fn download(repo: &str, dir: &Path, fetch: &Fetch) -> anyhow::Result<()> {
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT))
        .timeout_per_read(Some(STALL))
        .build()
        .new_agent();
    let listing = agent
        .get(&format!("{HUB}/api/models/{repo}/tree/main?recursive=true"))
        .call()?
        .body_mut()
        .read_to_string()?;
    let files: Vec<Entry> = serde_json::from_str::<Vec<Entry>>(&listing)?
        .into_iter()
        .filter(wanted)
        .collect();
    fetch
        .total
        .store(files.iter().map(|file| file.size).sum(), Ordering::Relaxed);

    for file in &files {
        let target = dir.join(&file.path);
        let present = fs::metadata(&target).is_ok_and(|meta| meta.len() == file.size);
        if !present {
            fetch_file(&agent, repo, file, &target, fetch)
                .with_context(|| format!("cannot download {}", file.path))?;
        } else {
            fetch.done.fetch_add(file.size, Ordering::Relaxed);
        }
    }
    if fetch.cancelled.load(Ordering::Relaxed) {
        bail!("cancelled");
    }
    File::create(dir.join(DONE))?;

    Ok(())
}

fn fetch_file(
    agent: &ureq::Agent,
    repo: &str,
    file: &Entry,
    target: &Path,
    fetch: &Fetch,
) -> anyhow::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut partial = target.as_os_str().to_owned();
    partial.push(format!(".{}.part", fetch.serial));
    let partial = PathBuf::from(partial);
    let mut response = agent
        .get(&format!("{HUB}/{repo}/resolve/main/{}", file.path))
        .call()?;
    let mut reader = response.body_mut().as_reader();
    if fetch.cancelled.load(Ordering::Relaxed) {
        bail!("cancelled");
    }
    let mut out = File::create(&partial)?;
    let mut buffer = vec![0; 1 << 20];

    loop {
        if fetch.cancelled.load(Ordering::Relaxed) {
            drop(out);
            let _ = fs::remove_file(&partial);
            bail!("cancelled");
        }
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        out.write_all(&buffer[..read])?;
        fetch.done.fetch_add(read as u64, Ordering::Relaxed);
    }
    out.flush()?;
    drop(out);
    fs::rename(&partial, target)?;

    Ok(())
}
