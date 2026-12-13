use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use super::Model;

#[derive(Clone, Copy)]
pub enum Failure {
    Microphone,
    Model,
}

impl Failure {
    pub fn message(self) -> &'static str {
        match self {
            Self::Microphone => "Cannot use the microphone. Check your input device and try again.",
            Self::Model => "Cannot load the voice model. Reinstall it in Settings.",
        }
    }
}

#[derive(Default)]
pub struct Shared {
    text: Mutex<(u64, String)>,
    level: AtomicU32,
    stop: AtomicBool,
    done: AtomicBool,
    failed: Mutex<Option<Failure>>,
}

impl Shared {
    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub fn set_level(&self, level: f32) {
        self.level.store(level.to_bits(), Ordering::Relaxed);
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
    pub fn start(folder: PathBuf, model: &'static Model) -> Self {
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();

        std::thread::spawn(move || {
            if let Err(failure) = run(folder, model, &worker)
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
fn run(folder: PathBuf, model: &Model, shared: &Arc<Shared>) -> Result<(), Failure> {
    super::engine::run(&folder, model, shared)
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn run(_: PathBuf, _: &Model, _: &Arc<Shared>) -> Result<(), Failure> {
    Err(Failure::Microphone)
}
