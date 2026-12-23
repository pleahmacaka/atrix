mod agents;
mod assets;
mod autoscroll;
mod chat;
mod chrome;
mod compose;
mod config_tree;
mod disk;
mod draft;
mod grain;
mod inbox;
mod invite;
mod knowledge;
mod mention;
mod menu;
mod motion;
mod onboarding;
mod options;
mod picker;
mod pop;
mod privacy;
mod seen;
mod settings;
mod shade;
mod smooth;
mod style;
mod touch;
mod transcript;
pub mod update;
pub mod voice;
mod workspace;

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use atrix_client::Remote;
use futures::channel::oneshot;
use gpui_kit::component::{Root, TitleBar};
use gpui_kit::{
    App, AppContext, Bounds, Context, Edges, Entity, Global, IntoElement, KeyBinding,
    ParentElement, Pixels, Render, Styled, Window, WindowBounds, WindowOptions, div,
    prelude::FluentBuilder,
};

gpui_kit::actions!(
    atrix,
    [
        SearchSessions,
        FindSessions,
        NewSession,
        Find,
        OpenSettings,
        ToggleSidebar,
        ClosePane,
        SplitPane,
        NextPane,
        PreviousPane,
        FocusLeft,
        FocusRight,
        FocusUp,
        FocusDown,
        Jump1,
        Jump2,
        Jump3,
        Jump4,
        Jump5,
        Jump6,
        Jump7,
        Jump8,
        Jump9,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        ToggleFullscreen,
    ]
);

pub const TITLE: &str = if cfg!(debug_assertions) {
    "Atrix Dev"
} else {
    "Atrix"
};

#[cfg(target_os = "macos")]
const FIND_KEYS: &str = "cmd-shift-f";

#[cfg(not(target_os = "macos"))]
const FIND_KEYS: &str = "ctrl-shift-f";

#[cfg(target_os = "macos")]
macro_rules! primary {
    ($key:literal) => {
        concat!("cmd-", $key)
    };
}

#[cfg(not(target_os = "macos"))]
macro_rules! primary {
    ($key:literal) => {
        concat!("ctrl-", $key)
    };
}

#[cfg(target_os = "macos")]
const SEARCH_KEYS: &str = "cmd-k";

#[cfg(not(target_os = "macos"))]
const SEARCH_KEYS: &str = "ctrl-k";

#[cfg(target_os = "macos")]
const NEW_KEYS: &str = "cmd-n";

#[cfg(not(target_os = "macos"))]
const NEW_KEYS: &str = "ctrl-n";

pub use assets::Assets;
pub use knowledge::store as notes;
pub use settings::Settings;
pub use workspace::Workspace;

pub struct Runtime(pub tokio::runtime::Handle);

impl Global for Runtime {}

pub type SaveRemote = Arc<dyn Fn(Option<&Remote>) + Send + Sync>;

#[derive(Clone)]
pub struct Profile {
    pub me: String,
    pub pairing: Option<String>,
    pub data_dir: Option<PathBuf>,
    pub save_remote: Option<SaveRemote>,
}

impl Global for Profile {}

pub struct SafeArea(pub fn() -> Edges<Pixels>);

impl Global for SafeArea {}

pub struct Scanner(pub fn() -> Result<Option<String>, String>);

impl Global for Scanner {}

pub struct Topmost(pub fn(&Window, bool));

impl Global for Topmost {}

pub use privacy::{Shot, Snapshot};

pub struct Parked;

impl Global for Parked {}

pub fn init(cx: &mut App, runtime: tokio::runtime::Handle, profile: Profile) {
    gpui_kit::init(cx);
    cx.bind_keys([
        KeyBinding::new(SEARCH_KEYS, SearchSessions, None),
        KeyBinding::new(FIND_KEYS, FindSessions, None),
        KeyBinding::new(NEW_KEYS, NewSession, None),
        KeyBinding::new(primary!("f"), Find, None),
        KeyBinding::new(primary!(","), OpenSettings, None),
        KeyBinding::new(primary!("b"), ToggleSidebar, None),
        KeyBinding::new(primary!("w"), ClosePane, None),
        KeyBinding::new(primary!("\\"), SplitPane, None),
        KeyBinding::new("ctrl-tab", NextPane, None),
        KeyBinding::new("ctrl-shift-tab", PreviousPane, None),
        KeyBinding::new("alt-left", FocusLeft, None),
        KeyBinding::new("alt-right", FocusRight, None),
        KeyBinding::new("alt-up", FocusUp, None),
        KeyBinding::new("alt-down", FocusDown, None),
        KeyBinding::new(primary!("1"), Jump1, None),
        KeyBinding::new(primary!("2"), Jump2, None),
        KeyBinding::new(primary!("3"), Jump3, None),
        KeyBinding::new(primary!("4"), Jump4, None),
        KeyBinding::new(primary!("5"), Jump5, None),
        KeyBinding::new(primary!("6"), Jump6, None),
        KeyBinding::new(primary!("7"), Jump7, None),
        KeyBinding::new(primary!("8"), Jump8, None),
        KeyBinding::new(primary!("9"), Jump9, None),
        KeyBinding::new(primary!("="), ZoomIn, None),
        KeyBinding::new(primary!("-"), ZoomOut, None),
        KeyBinding::new(primary!("0"), ResetZoom, None),
        KeyBinding::new("f11", ToggleFullscreen, None),
    ]);
    style::load_fonts(cx);
    let settings = Settings::load(profile.data_dir.as_ref());
    style::apply_theme(&settings, cx);
    cx.set_reduce_motion(!settings.motion);
    cx.set_global(settings);
    cx.set_global(inbox::Inbox::default());
    privacy::init(cx);
    cx.set_global(Runtime(runtime));
    cx.set_global(profile);
    cx.on_app_quit(|_| {
        disk::flush();
        async {}
    })
    .detach();
}

pub fn open(
    cx: &mut App,
    remote: Option<Remote>,
    bounds: Option<Bounds<Pixels>>,
    focus: bool,
) -> anyhow::Result<()> {
    if workspace::MOBILE || remote.is_none() || Settings::get(cx).onboarded {
        return open_main(cx, remote, bounds, focus);
    }

    let main = remote.clone();
    onboarding::open(
        cx,
        remote,
        focus,
        Some(Box::new(move |cx| open_main(cx, main, bounds, focus))),
    )
}

fn open_main(
    cx: &mut App,
    remote: Option<Remote>,
    bounds: Option<Bounds<Pixels>>,
    focus: bool,
) -> anyhow::Result<()> {
    cx.open_window(window_options(cx, bounds, focus), |window, cx| {
        let workspace = cx.new(|cx| Workspace::new(remote, window, cx));
        let lock = (!touch::MOBILE).then(|| cx.new(|cx| privacy::Lock::new(false, window, cx)));
        let frame = cx.new(|_| Frame { workspace, lock });
        cx.new(|cx| Root::new(frame, window, cx))
    })?;

    Ok(())
}

fn window_options(cx: &App, bounds: Option<Bounds<Pixels>>, focus: bool) -> WindowOptions {
    let mut options = WindowOptions {
        window_bounds: bounds.map(WindowBounds::Windowed),
        focus,
        window_background: Settings::get(cx).background(),
        app_id: Some("atrix".into()),
        ..TitleBar::window_options()
    };
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title = Some(TITLE.into());
    }

    options
}

struct Frame {
    workspace: Entity<Workspace>,
    lock: Option<Entity<privacy::Lock>>,
}

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .relative()
            .child(self.workspace.clone())
            .children(self.lock.clone())
            .when(touch::MOBILE, |frame| frame.child(touch::release()))
    }
}

pub(crate) fn visible(cx: &mut App) -> bool {
    (cx.windows().into_iter()).any(|window| {
        window
            .update(cx, |_, window, _| window.is_visible())
            .unwrap_or(true)
    })
}

fn spawn<T: Send + 'static>(
    cx: &App,
    future: impl Future<Output = T> + Send + 'static,
) -> oneshot::Receiver<T> {
    let (tx, rx) = oneshot::channel();
    cx.global::<Runtime>().0.spawn(async move {
        let _ = tx.send(future.await);
    });

    rx
}
