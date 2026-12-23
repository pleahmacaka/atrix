use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use gpui_kit::{App, Context, Task};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::Profile;

const PAUSE: Duration = Duration::from_millis(300);

static WRITING: Mutex<()> = Mutex::new(());

pub fn load<T: DeserializeOwned>(key: &str, cx: &App) -> Option<T> {
    let text = std::fs::read_to_string(path(key, cx)?).ok()?;

    serde_json::from_str(&text).ok()
}

pub fn keep<V: 'static, T: Serialize + Send + 'static>(
    key: &str,
    cx: &mut Context<V>,
    snapshot: impl FnOnce(&V, &App) -> Option<T> + 'static,
) -> Task<()> {
    let Some(path) = path(key, cx) else {
        return Task::ready(());
    };

    soon(cx, snapshot, move |draft| write(&path, draft))
}

pub fn soon<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    snapshot: impl FnOnce(&V, &App) -> T + 'static,
    save: impl FnOnce(T) + Send + 'static,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(PAUSE).await;
        let Ok(draft) = this.read_with(cx, |this, cx| snapshot(this, cx)) else {
            return;
        };
        cx.background_executor()
            .spawn(async move {
                let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
                save(draft);
            })
            .await;
    })
}

pub fn write<T: Serialize>(path: &Path, draft: Option<T>) {
    let written = match draft {
        Some(draft) => serde_json::to_string(&draft)
            .map_err(std::io::Error::other)
            .and_then(|json| {
                path.parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| std::fs::write(path, json))
            }),
        None => match std::fs::remove_file(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            removed => removed,
        },
    };
    if let Err(error) = written {
        log::warn!("cannot keep draft: {error}");
    }
}

pub fn path(key: &str, cx: &App) -> Option<PathBuf> {
    let name: String = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();

    cx.global::<Profile>()
        .data_dir
        .as_ref()
        .map(|dir| dir.join("drafts").join(format!("{name}.json")))
}
