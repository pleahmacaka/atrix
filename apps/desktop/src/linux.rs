use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::Context;
use gpui_kit::App;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt, EventMask};

const LOCK: &str = if cfg!(debug_assertions) {
    "atrix-dev.sock"
} else {
    "atrix.sock"
};

static CLAIMED: Mutex<Option<UnixListener>> = Mutex::new(None);

fn socket() -> PathBuf {
    dirs::runtime_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(LOCK)
}

pub fn claim() -> bool {
    let path = socket();
    if UnixStream::connect(&path).is_ok() {
        return false;
    }

    if let Err(error) = std::fs::remove_file(&path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("cannot clear the window lock: {error:#}");
    }
    match UnixListener::bind(&path) {
        Ok(listener) => {
            if let Ok(mut claimed) = CLAIMED.lock() {
                *claimed = Some(listener);
            }
        }
        Err(error) => log::warn!("cannot claim the window lock: {error:#}"),
    }

    true
}

pub fn raise() -> bool {
    UnixStream::connect(socket()).is_ok_and(|mut stream| stream.write_all(&[1]).is_ok())
}

pub fn listen(cx: &mut App) {
    let Some(listener) = CLAIMED.lock().ok().and_then(|mut claimed| claimed.take()) else {
        return;
    };
    let (knock, mut knocked) = tokio::sync::mpsc::unbounded_channel();

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut byte = [0];
            let raised = stream.and_then(|mut stream| stream.read(&mut byte));
            if raised.is_ok_and(|read| read == 1) && knock.send(()).is_err() {
                return;
            }
        }
    });

    cx.spawn(async move |cx| {
        while knocked.recv().await.is_some() {
            cx.update(|cx| {
                cx.activate(true);
                for window in cx.windows() {
                    if let Err(error) = window.update(cx, |_, window, _| window.activate_window()) {
                        log::warn!("cannot raise the window: {error:#}");
                    }
                }
            });
        }
    })
    .detach();
}

pub fn pinnable() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_none_or(|display| display.is_empty())
}

pub fn topmost(window: &gpui_kit::Window, on: bool) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Xcb(handle) = handle.as_raw() else {
        return;
    };

    if let Err(error) = above(handle.window.get(), on) {
        log::warn!("cannot pin the window: {error:#}");
    }
}

fn above(window: u32, on: bool) -> anyhow::Result<()> {
    let (connection, screen) = x11rb::connect(None)?;
    let root = connection
        .setup()
        .roots
        .get(screen)
        .context("no X screen")?
        .root;
    let state = connection
        .intern_atom(false, b"_NET_WM_STATE")?
        .reply()?
        .atom;
    let above = connection
        .intern_atom(false, b"_NET_WM_STATE_ABOVE")?
        .reply()?
        .atom;
    let event = ClientMessageEvent::new(32, window, state, [u32::from(on), above, 0, 1, 0]);

    connection.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        event,
    )?;
    // closing right after the request drops it before the window manager sees it
    connection.get_input_focus()?.reply()?;

    Ok(())
}
