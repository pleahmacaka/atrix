use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tokio::runtime::Handle;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
#[cfg(windows)]
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
#[cfg(windows)]
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, PostThreadMessageW, TranslateMessage, WM_QUIT,
};

const SIZE: u32 = 32;

const SAMPLES: u32 = 4;

const ACCENT: [f32; 3] = [59., 130., 246.];

const DEBOUNCE: Duration = Duration::from_millis(800);

pub struct Tray {
    thread: JoinHandle<()>,
    stop: Stop,
}

#[cfg(windows)]
type Stop = Option<u32>;

#[cfg(not(windows))]
type Stop = Option<Sender<()>>;

impl Tray {
    pub fn close(self) {
        #[cfg(windows)]
        if let Some(id) = self.stop {
            unsafe { PostThreadMessageW(id, WM_QUIT, 0, 0) };
        }
        #[cfg(not(windows))]
        drop(self.stop);
        if self.thread.join().is_err() {
            log::warn!("the tray thread panicked");
        }
    }
}

pub fn spawn(runtime: Handle, token: String, dir: PathBuf) -> Tray {
    let (ready, started) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        if let Err(error) = run(runtime, token, dir, ready) {
            log::warn!("cannot show the tray icon: {error:#}");
        }
    });

    Tray {
        thread,
        stop: started.recv().ok().flatten(),
    }
}

fn run(runtime: Handle, token: String, dir: PathBuf, ready: Sender<Stop>) -> anyhow::Result<()> {
    let open = MenuItem::new("Open Atrix", true, None);
    let quit = MenuItem::new("Quit Atrix", true, None);
    let menu = Menu::with_items(&[&open, &quit])?;
    let _tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("Atrix")
        .with_icon(Icon::from_rgba(glyph(), SIZE, SIZE)?)
        .build()?;
    #[cfg(windows)]
    let _ = ready.send(Some(unsafe { GetCurrentThreadId() }));
    #[cfg(not(windows))]
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    #[cfg(not(windows))]
    let _ = ready.send(Some(stop));

    let (opening, quitting) = (open.id().clone(), quit.id().clone());
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
        if event.id == opening {
            show();
        } else if event.id == quitting {
            let token = token.clone();
            if let Err(error) = std::fs::write(dir.join(crate::QUIT), "") {
                log::warn!("cannot mark the quit: {error:#}");
            }
            runtime.spawn(async move {
                if let Ok((host, _)) = atrix_client::local(crate::port(), &token).await
                    && let Err(error) = host.quit().await
                {
                    log::warn!("cannot stop the host: {error:#}");
                }
            });
        }
    })));
    TrayIconEvent::set_event_handler(Some(|event: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            show();
        }
    }));

    #[cfg(windows)]
    {
        let mut message: MSG = unsafe { std::mem::zeroed() };
        while unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } > 0 {
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
    #[cfg(not(windows))]
    while stopped.recv().is_ok() {}

    Ok(())
}

fn show() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);

    if let Ok(mut last) = LAST.lock() {
        if last.is_some_and(|at| at.elapsed() < DEBOUNCE) {
            return;
        }
        *last = Some(Instant::now());
    }
    if crate::instance::raise() {
        return;
    }

    let launched = std::env::current_exe().and_then(|exe| {
        Command::new(exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    });
    if let Err(error) = launched {
        log::warn!("cannot open Atrix: {error:#}");
    }
}

fn segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);

    ((p.0 - a.0 - t * dx).powi(2) + (p.1 - a.1 - t * dy).powi(2)).sqrt()
}

fn inside_square(p: (f32, f32)) -> bool {
    let (size, radius) = (SIZE as f32, 7.);
    let qx = (p.0 - size / 2.).abs() - (size / 2. - radius);
    let qy = (p.1 - size / 2.).abs() - (size / 2. - radius);

    (qx.max(0.).powi(2) + qy.max(0.).powi(2)).sqrt() + qx.max(qy).min(0.) <= radius
}

fn on_letter(p: (f32, f32)) -> bool {
    let strokes = [
        ((9.5, 25.), (16., 7.)),
        ((16., 7.), (22.5, 25.)),
        ((12., 19.), (20., 19.)),
    ];

    strokes.iter().any(|(a, b)| segment(p, *a, *b) <= 1.8)
}

fn glyph() -> Vec<u8> {
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    let total = (SAMPLES * SAMPLES) as f32;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let (mut fill, mut letter) = (0., 0.);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let p = (
                        x as f32 + (sx as f32 + 0.5) / SAMPLES as f32,
                        y as f32 + (sy as f32 + 0.5) / SAMPLES as f32,
                    );
                    if inside_square(p) {
                        fill += 1.;
                        if on_letter(p) {
                            letter += 1.;
                        }
                    }
                }
            }
            let white = if fill > 0. { letter / fill } else { 0. };
            for channel in ACCENT {
                rgba.push((channel + (255. - channel) * white).round() as u8);
            }
            rgba.push((fill / total * 255.).round() as u8);
        }
    }

    rgba
}
