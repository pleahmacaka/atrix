use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gpui_kit::{App, AppContext};
use serde::Serialize;
use serde::de::DeserializeOwned;

const SETTLE: Duration = Duration::from_millis(400);

static WAITING: Mutex<BTreeMap<PathBuf, String>> = Mutex::new(BTreeMap::new());

static WRITING: Mutex<()> = Mutex::new(());

fn hold<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = std::fs::read(path).ok()?;

    match serde_json::from_slice(&bytes) {
        Ok(value) => Some(value),
        Err(error) => {
            log::warn!("cannot read {}: {error}", path.display());
            if let Err(error) = std::fs::copy(path, path.with_extension("json.bad")) {
                log::warn!("cannot keep a copy of {}: {error}", path.display());
            }
            None
        }
    }
}

pub fn later(path: PathBuf, value: &impl Serialize, cx: &App) {
    let text = match serde_json::to_string_pretty(value) {
        Ok(text) => text,
        Err(error) => {
            log::warn!("cannot save {}: {error}", path.display());
            return;
        }
    };
    if hold(&WAITING).insert(path.clone(), text).is_some() {
        return;
    }

    let settled = cx.background_executor().timer(SETTLE);
    cx.background_spawn(async move {
        settled.await;
        let _writing = hold(&WRITING);
        let text = hold(&WAITING).remove(&path);
        if let Some(text) = text {
            write(&path, &text);
        }
    })
    .detach();
}

pub fn flush() {
    let _writing = hold(&WRITING);
    let waiting = std::mem::take(&mut *hold(&WAITING));

    for (path, text) in waiting {
        write(&path, &text);
    }
}

fn write(path: &Path, text: &str) {
    let temp = path.with_extension("json.tmp");
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&temp, text))
        .and_then(|()| std::fs::rename(&temp, path));

    if let Err(error) = written {
        log::warn!("cannot save {}: {error}", path.display());
    }
}
