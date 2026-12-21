#![windows_subsystem = "windows"]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::Context;
use atrix_client::{PORT, Remote};
use atrix_ui::Profile;
use gpui_kit::{Bounds, px, size};

#[cfg(windows)]
mod instance;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod instance;
mod mcp;
#[cfg(any(windows, target_os = "linux"))]
mod tray;

const HOST_FLAG: &str = "--host";

const MCP_FLAG: &str = "--mcp";

const QUIT: &str = "quit";

const VERSION: &str = env!("CARGO_PKG_VERSION");

const HOST_WAIT: Duration = Duration::from_secs(20);

const HOST_WATCH: Duration = Duration::from_secs(3);

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(
        env_logger::Env::default()
            .default_filter_or("warn,atrix=info,atrix_host=info,atrix_client=info,atrix_ui=info"),
    )
    .init();

    let runtime = tokio::runtime::Runtime::new()?;
    let dir = home()?;
    let me = whoami();
    let token = token(&dir)?;

    match std::env::args().nth(1).as_deref() {
        Some(HOST_FLAG) => return runtime.block_on(serve(dir, token, me)),
        Some(MCP_FLAG) => {
            return runtime.block_on(async {
                wake(&dir, &token).await;
                mcp::serve(port(), token, dir).await
            });
        }
        Some(atrix_host::REMOTE_MCP_FLAG) => {
            return runtime.block_on(mcp::remote::serve(port(), token));
        }
        _ => {}
    }

    #[cfg(any(windows, target_os = "linux"))]
    if !probe() && !instance::claim() {
        instance::raise();
        return Ok(());
    }
    let marker = dir.join(QUIT);
    if let Err(error) = std::fs::remove_file(&marker)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("cannot clear the quit marker: {error:#}");
    }

    let local = runtime.block_on(connect(&dir, &token))?;
    let stopping = Arc::new(AtomicBool::new(false));
    let watcher = runtime.spawn(keep_host(dir.clone(), token.clone(), stopping.clone()));
    atrix_client::route_through(port(), token);
    let pairing = Some(local.link());
    let handle = runtime.handle().clone();
    let host = local.clone();
    let quitting = handle.clone();

    gpui_kit::application()
        .with_assets(atrix_ui::Assets)
        .run(move |cx| {
            cx.spawn(async move |cx| {
                if watcher.await.is_ok() {
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();

            let restarted = Arc::new(AtomicBool::new(false));
            cx.on_app_restart({
                let (stopping, restarted) = (stopping.clone(), restarted.clone());
                let (host, quitting) = (host.clone(), quitting.clone());
                move |_| {
                    stopping.store(true, Ordering::Relaxed);
                    restarted.store(true, Ordering::Relaxed);
                    stop_host(&quitting, &host);
                }
            })
            .detach();

            cx.on_app_quit(move |cx| {
                stopping.store(true, Ordering::Relaxed);
                let stays = atrix_ui::Settings::get(cx).background || marker.exists();
                if !stays && !restarted.load(Ordering::Relaxed) {
                    stop_host(&quitting, &host);
                }
                async {}
            })
            .detach();

            atrix_ui::init(
                cx,
                handle,
                Profile {
                    me,
                    pairing,
                    data_dir: Some(dir),
                    save_remote: None,
                },
            );
            #[cfg(windows)]
            cx.set_global(atrix_ui::Topmost(instance::topmost));
            #[cfg(target_os = "linux")]
            {
                instance::listen(cx);
                if instance::pinnable() {
                    cx.set_global(atrix_ui::Topmost(instance::topmost));
                }
            }
            if probe() {
                cx.set_global(atrix_ui::Parked);
            }

            let bounds = Bounds::centered(None, size(px(1100.), px(760.)), cx);
            if let Err(error) = atrix_ui::open(cx, Some(local), Some(bounds), !probe()) {
                eprintln!("cannot open the window: {error:#}");
                cx.quit();
            }
            #[cfg(windows)]
            if probe() {
                instance::park();
            }
        });

    Ok(())
}

async fn serve(dir: PathBuf, token: String, owner: String) -> anyhow::Result<()> {
    #[cfg(any(windows, target_os = "linux"))]
    let tray = (!probe()).then(|| {
        tray::spawn(
            tokio::runtime::Handle::current(),
            token.clone(),
            dir.clone(),
        )
    });
    if let Some(exe) = outside() {
        atrix_host::keep_global_mcp(dir.clone(), exe);
    }
    let host = atrix_host::start(atrix_host::Config {
        port: port(),
        token,
        owner,
        name: gethostname::gethostname().to_string_lossy().into_owned(),
        speech: Some(Arc::new(Voice(dir.clone()))),
        dir,
        version: build(),
    })
    .await?;
    host.stopped().await;
    #[cfg(any(windows, target_os = "linux"))]
    if let Some(tray) = tray {
        tray.close();
    }

    Ok(())
}

struct Voice(PathBuf);

impl atrix_host::Recognizer for Voice {
    fn installed(&self) -> bool {
        atrix_ui::voice::ready(&self.0).is_some()
    }

    fn loaded(&self) -> bool {
        atrix_ui::voice::loaded()
    }

    fn language(&self, wanted: Option<&str>) -> &'static str {
        atrix_ui::voice::language(wanted)
    }

    fn recognize(&self, samples: &[f32], language: &str) -> anyhow::Result<String> {
        atrix_ui::voice::recognize(&self.0, samples, language)
    }
}

async fn connect(dir: &Path, token: &str) -> anyhow::Result<Remote> {
    if let Ok((host, version)) = atrix_client::local(port(), token).await {
        if version == build() {
            return Ok(host);
        }
        let busy = host
            .sessions()
            .await
            .is_ok_and(|sessions| sessions.iter().any(|session| session.open));
        if busy {
            return Ok(host);
        }

        if let Err(error) = host.quit().await {
            log::info!("the old host refused to stop: {error:#}");
        }
        wait(|| async { atrix_client::local(port(), token).await.is_err() }).await?;
    }

    launch(dir)?;
    wait(|| async { atrix_client::local(port(), token).await.is_ok() }).await?;

    Ok(atrix_client::local(port(), token).await?.0)
}

fn stop_host(runtime: &tokio::runtime::Handle, host: &Remote) {
    let host = host.clone();
    let ended = runtime
        .block_on(async move { tokio::time::timeout(Duration::from_secs(3), host.quit()).await });
    if !matches!(ended, Ok(Ok(()))) {
        log::warn!("the host did not stop");
    }
}

fn build() -> String {
    if !cfg!(debug_assertions) {
        return VERSION.to_owned();
    }

    let stamp = std::env::current_exe()
        .and_then(std::fs::metadata)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_secs());

    format!("{VERSION}+dev.{stamp}")
}

async fn keep_host(dir: PathBuf, token: String, stopping: Arc<AtomicBool>) {
    let up = || async { atrix_client::local(port(), &token).await.is_ok() };
    loop {
        tokio::time::sleep(HOST_WATCH).await;
        if stopping.load(Ordering::Relaxed) || up().await || stopping.load(Ordering::Relaxed) {
            continue;
        }
        if dir.join(QUIT).exists() {
            return;
        }

        log::warn!("the local host stopped, starting it again");
        if let Err(error) = launch(&dir) {
            log::warn!("cannot start the local host: {error:#}");
            continue;
        }
        if let Err(error) = wait(up).await {
            log::warn!("{error:#}");
        }
    }
}

async fn wait<F: Future<Output = bool>>(done: impl Fn() -> F) -> anyhow::Result<()> {
    let start = Instant::now();
    while !done().await {
        anyhow::ensure!(
            start.elapsed() < HOST_WAIT,
            "the background host did not start"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    Ok(())
}

fn launch(dir: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("host.log"))?;
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg(HOST_FLAG)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

        let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
        // a job without breakaway rights rejects the flag, and its kill-on-close would take the host down with the window
        if command
            .creation_flags(flags | CREATE_BREAKAWAY_FROM_JOB)
            .spawn()
            .is_ok()
        {
            return Ok(());
        }
        command.creation_flags(flags);
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);

    command.spawn()?;

    Ok(())
}

fn port() -> u16 {
    std::env::var("ATRIX_PORT")
        .ok()
        .and_then(|port| port.parse().ok())
        .unwrap_or(PORT)
}

fn outside() -> Option<PathBuf> {
    let custom = ["ATRIX_HOME", "ATRIX_PORT", "ATRIX_PROBE"]
        .iter()
        .any(|name| std::env::var_os(name).is_some());

    (!custom && !cfg!(debug_assertions))
        .then(std::env::current_exe)
        .and_then(Result::ok)
}

async fn wake(dir: &Path, token: &str) {
    let up = || async { atrix_client::local(port(), token).await.is_ok() };
    if up().await {
        return;
    }

    if let Err(error) = launch(dir) {
        log::warn!("cannot start the local host: {error:#}");
        return;
    }
    if let Err(error) = wait(up).await {
        log::warn!("{error:#}");
    }
}

fn probe() -> bool {
    std::env::var_os("ATRIX_PROBE").is_some()
}

fn home() -> anyhow::Result<PathBuf> {
    if let Some(dir) = std::env::var_os("ATRIX_HOME") {
        return Ok(PathBuf::from(dir));
    }
    Ok(dirs::home_dir()
        .context("no home directory")?
        .join(".atrix"))
}

fn token(dir: &Path) -> anyhow::Result<String> {
    let path = dir.join("token");

    if let Ok(token) = std::fs::read_to_string(&path)
        && !token.trim().is_empty()
    {
        return Ok(token.trim().to_owned());
    }

    let token = uuid::Uuid::new_v4().simple().to_string();
    std::fs::create_dir_all(dir)?;
    std::fs::write(&path, &token)?;

    Ok(token)
}

fn whoami() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "me".to_owned())
}
