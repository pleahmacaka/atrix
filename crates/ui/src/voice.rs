use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use gpui_kit::App;
use serde::Deserialize;

use crate::Profile;

pub mod call;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod engine;
mod listen;
pub mod mic;
pub mod route;
mod speak;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use engine::{language, loaded, recognize};

const HUB: &str = "https://huggingface.co";

const DONE: &str = ".complete";

const CONNECT: Duration = Duration::from_secs(15);

const RECHECK: Duration = Duration::from_secs(2);

type Probe = Option<(PathBuf, Instant, Option<usize>)>;

static READY: Mutex<Probe> = Mutex::new(None);

const STALL: Duration = Duration::from_secs(30);

static SERIAL: AtomicU64 = AtomicU64::new(0);

pub struct Model {
    pub repo: &'static str,
    pub name: &'static str,
    pub size: &'static str,
    pub encoder: &'static str,
    pub decoder: &'static str,
    pub tokens: &'static str,
}

impl Model {
    fn files(&self) -> [&'static str; 3] {
        [self.encoder, self.decoder, self.tokens]
    }
}

pub const MODELS: [Model; 1] = [Model {
    repo: "csukuangfj/sherpa-onnx-cohere-transcribe-2.0-nano-int8",
    name: "Cohere Transcribe 2 Nano",
    size: "955 MB",
    encoder: "cohere-encoder.int8.onnx",
    decoder: "cohere-decoder.int8.onnx",
    tokens: "tokens.txt",
}];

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
        match self.bytes() {
            (_, 0) => 0.,
            (done, total) => done as f32 / total as f32,
        }
    }

    pub fn finished(&self) -> bool {
        self.finished.load(Ordering::Relaxed)
    }

    pub fn bytes(&self) -> (u64, u64) {
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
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

pub fn ready(data: &Path) -> Option<(&'static Model, PathBuf)> {
    let model = MODELS.get(probe(data)?)?;

    Some((model, folder(data, model)))
}

fn probe(data: &Path) -> Option<usize> {
    let scan = || MODELS.iter().position(|model| installed(data, model));
    let Ok(mut cached) = READY.lock() else {
        return scan();
    };
    if let Some((path, at, index)) = cached.as_ref()
        && path == data
        && at.elapsed() < RECHECK
    {
        return *index;
    }
    let index = scan();
    *cached = Some((data.to_path_buf(), Instant::now(), index));

    index
}

fn forget() {
    if let Ok(mut probe) = READY.lock() {
        *probe = None;
    }
}

pub fn selected(cx: &App) -> Option<(&'static Model, PathBuf)> {
    let data = cx.global::<Profile>().data_dir.as_deref()?;

    ready(data)
}

pub fn remove(data: &Path, model: &Model) -> anyhow::Result<()> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    engine::unload();
    forget();
    match fs::remove_dir_all(folder(data, model)) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

pub fn leftovers(data: &Path) -> Vec<(String, u64)> {
    let known: Vec<PathBuf> = MODELS.iter().map(|model| folder(data, model)).collect();
    let Ok(entries) = fs::read_dir(data.join("models")) else {
        return Vec::new();
    };
    let mut found: Vec<(String, u64)> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| !known.contains(&entry.path()))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            Some((name, weight(&entry.path())))
        })
        .collect();
    found.sort();

    found
}

pub fn discard(data: &Path, name: &str) -> anyhow::Result<()> {
    if Path::new(name).file_name() != Some(name.as_ref()) {
        bail!("{name} is not a model folder");
    }

    Ok(fs::remove_dir_all(data.join("models").join(name))?)
}

fn weight(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };

    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => weight(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |meta| meta.len()),
            _ => 0,
        })
        .sum()
}

pub fn start(data: &Path, model: &'static Model) -> Arc<Fetch> {
    let fetch = Arc::new(Fetch {
        serial: SERIAL.fetch_add(1, Ordering::Relaxed),
        ..Fetch::default()
    });
    let dir = folder(data, model);
    let worker = fetch.clone();

    std::thread::spawn(move || {
        if let Err(error) = download(model, &dir, &worker) {
            log::warn!("cannot download {}: {error:#}", model.repo);
            if let Ok(mut failed) = worker.failed.lock() {
                *failed = Some(error.to_string());
            }
        }
        worker.finished.store(true, Ordering::Relaxed);
    });

    fetch
}

fn hub() -> String {
    std::env::var("ATRIX_MODELS_URL")
        .ok()
        .filter(|_| cfg!(debug_assertions))
        .unwrap_or_else(|| HUB.to_owned())
}

fn download(model: &Model, dir: &Path, fetch: &Fetch) -> anyhow::Result<()> {
    let repo = model.repo;
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT))
        .timeout_per_read(Some(STALL))
        .build()
        .new_agent();
    let listing = agent
        .get(&format!(
            "{}/api/models/{repo}/tree/main?recursive=true",
            hub()
        ))
        .call()?
        .body_mut()
        .read_to_string()?;
    let files: Vec<Entry> = serde_json::from_str::<Vec<Entry>>(&listing)?
        .into_iter()
        .filter(|entry| entry.kind == "file" && model.files().contains(&entry.path.as_str()))
        .collect();
    if files.len() != model.files().len() {
        bail!("{repo} is missing model files");
    }
    fetch
        .total
        .store(files.iter().map(|file| file.size).sum(), Ordering::Relaxed);

    sweep(dir);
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
    forget();

    Ok(())
}

fn sweep(dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|kind| kind == "part") {
            let _ = fs::remove_file(path);
        }
    }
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
        .get(&format!("{}/{repo}/resolve/main/{}", hub(), file.path))
        .call()?;
    let copied = copy(response.body_mut().as_reader(), &partial, fetch)
        .and_then(|()| Ok(fs::rename(&partial, target)?));
    if copied.is_err() {
        let _ = fs::remove_file(&partial);
    }

    copied
}

fn copy(mut reader: impl Read, partial: &Path, fetch: &Fetch) -> anyhow::Result<()> {
    let mut out = File::create(partial)?;
    let mut buffer = vec![0; 1 << 20];

    loop {
        if fetch.cancelled.load(Ordering::Relaxed) {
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

    Ok(())
}
