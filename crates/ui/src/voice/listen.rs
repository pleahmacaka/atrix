use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use atrix_client::Remote;

use super::Model;

#[derive(Clone, Copy)]
pub enum Failure {
    Microphone,
    Busy,
    Model,
    Remote,
}

impl Failure {
    pub fn notice(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Microphone => Some((
                "No microphone found",
                "Connect a microphone, then try again.",
            )),
            Self::Busy => Some((
                "Microphone unavailable",
                "Close other apps using the microphone, then try again.",
            )),
            Self::Model | Self::Remote => None,
        }
    }

    pub fn message(self) -> Option<&'static str> {
        match self {
            Self::Microphone | Self::Busy => None,
            Self::Model => Some("Cannot load the voice model. Reinstall it in Settings."),
            Self::Remote => {
                Some("Cannot reach the recognition device. Check that it is online and try again.")
            }
        }
    }
}

pub enum Target {
    Local(PathBuf, &'static Model),
    Remote(Remote, tokio::runtime::Handle),
}

pub type Resolve = Box<dyn FnOnce() -> Result<Target, Failure> + Send>;

#[derive(Default)]
pub struct Shared {
    text: Mutex<(u64, String)>,
    level: AtomicU32,
    stop: AtomicBool,
    done: AtomicBool,
    failed: Mutex<Option<Failure>>,
    held: Arc<Mutex<Vec<f32>>>,
    rate: AtomicI32,
}

impl Shared {
    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub fn set_level(&self, level: f32) {
        self.level.store(level.to_bits(), Ordering::Relaxed);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn set_rate(&self, rate: i32) {
        self.rate.store(rate, Ordering::Relaxed);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn buffer(&self) -> Arc<Mutex<Vec<f32>>> {
        self.held.clone()
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn publish(&self, text: String) {
        if let Ok(mut current) = self.text.lock()
            && current.1 != text
        {
            *current = (current.0 + 1, text);
        }
    }
}

pub struct Dictation {
    shared: Arc<Shared>,
}

impl Dictation {
    pub fn start(resolve: Resolve, input: Option<String>) -> Self {
        Self::resume(resolve, input, Vec::new())
    }

    pub fn resume(resolve: Resolve, input: Option<String>, held: Vec<f32>) -> Self {
        Self::spawn(move |shared| run(resolve, input.as_deref(), held, shared))
    }

    pub fn held(&self) -> Vec<f32> {
        self.shared
            .held
            .lock()
            .map(|mut held| std::mem::take(&mut *held))
            .unwrap_or_default()
    }

    pub fn recent(&self) -> (Vec<f32>, i32) {
        let held = self
            .shared
            .held
            .lock()
            .map(|held| held.clone())
            .unwrap_or_default();

        (held, self.shared.rate.load(Ordering::Relaxed))
    }

    pub fn meter(input: Option<String>) -> Self {
        Self::spawn(move |shared| meter(input.as_deref(), shared))
    }

    fn spawn(job: impl FnOnce(&Arc<Shared>) -> Result<(), Failure> + Send + 'static) -> Self {
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();

        std::thread::spawn(move || {
            if let Err(failure) = job(&worker)
                && let Ok(mut failed) = worker.failed.lock()
            {
                *failed = Some(failure);
            }
            worker.set_level(0.);
            worker.done.store(true, Ordering::Release);
        });

        Self { shared }
    }

    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }

    pub fn stopping(&self) -> bool {
        self.shared.stopping()
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.shared.level.load(Ordering::Relaxed))
    }

    pub fn text(&self, seen: u64) -> Option<(u64, String)> {
        let current = self.shared.text.lock().ok()?;

        (current.0 != seen).then(|| current.clone())
    }

    pub fn done(&self) -> bool {
        self.shared.done.load(Ordering::Acquire)
    }

    pub fn failed(&self) -> Option<Failure> {
        self.shared.failed.lock().ok().and_then(|failed| *failed)
    }
}

impl Drop for Dictation {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn run(
    resolve: Resolve,
    input: Option<&str>,
    held: Vec<f32>,
    shared: &Arc<Shared>,
) -> Result<(), Failure> {
    super::engine::run(resolve, input, held, shared)
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn run(_: Resolve, _: Option<&str>, _: Vec<f32>, _: &Arc<Shared>) -> Result<(), Failure> {
    Err(Failure::Microphone)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn meter(input: Option<&str>, shared: &Arc<Shared>) -> Result<(), Failure> {
    super::engine::meter(input, shared)
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn meter(_: Option<&str>, _: &Arc<Shared>) -> Result<(), Failure> {
    Err(Failure::Microphone)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use super::engine::{has_input, inputs, once};

#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn once(_: &std::path::Path, _: &Model, _: &[f32], _: i32) -> Option<String> {
    None
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn inputs() -> Vec<(String, String)> {
    Vec::new()
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn has_input() -> bool {
    false
}
