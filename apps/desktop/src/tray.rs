use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tokio::runtime::Handle;
#[cfg(windows)]
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
#[cfg(windows)]
use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};

const SIZE: u32 = 32;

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
        if let Err(error) = run(quitter(runtime, token, dir), &ready) {
            log::warn!("cannot show the tray icon: {error:#}");
        }
    });

    Tray {
        thread,
        stop: started.recv().ok().flatten(),
    }
}

fn quitter(runtime: Handle, token: String, dir: PathBuf) -> impl Fn() + 'static {
    move || {
        if let Err(error) = std::fs::write(dir.join(crate::QUIT), "") {
            log::warn!("cannot mark the quit: {error:#}");
        }
        let token = token.clone();
        runtime.spawn(async move {
            if let Ok((host, _)) = atrix_client::local(crate::port(), &token).await
                && let Err(error) = host.quit().await
            {
                log::warn!("cannot stop the host: {error:#}");
            }
        });
    }
}

#[cfg(windows)]
fn run(quit: impl Fn() + 'static, ready: &Sender<Stop>) -> anyhow::Result<()> {
    native::run(Box::new(quit), || {
        let _ = ready.send(Some(unsafe { GetCurrentThreadId() }));
    })
}

#[cfg(windows)]
mod native {
    use std::cell::RefCell;
    use std::ptr::{null, null_mut};

    use anyhow::bail;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
        DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, MF_STRING, MSG,
        PostMessageW, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TPM_NONOTIFY,
        TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP, WM_CONTEXTMENU,
        WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
    };

    const CALLBACK: u32 = WM_APP + 1;

    const OPEN: i32 = 1;

    const QUIT: i32 = 2;

    struct State {
        data: NOTIFYICONDATAW,
        restart: u32,
        quit: Box<dyn Fn()>,
    }

    thread_local! {
        static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn run(quit: Box<dyn Fn()>, started: impl FnOnce()) -> anyhow::Result<()> {
        let instance = unsafe { GetModuleHandleW(null()) };
        let class = wide("atrix_tray");
        let window = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..unsafe { std::mem::zeroed() }
        };
        if unsafe { RegisterClassW(&window) } == 0 {
            bail!(std::io::Error::last_os_error());
        }
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            )
        };
        if hwnd.is_null() {
            bail!(std::io::Error::last_os_error());
        }

        let mut pixels = super::glyph()?;
        let mask: Vec<u8> = pixels
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .map(|pixel| {
                pixel.swap(0, 2);
                u8::MAX - pixel[3]
            })
            .collect();
        let size = super::SIZE as i32;
        let icon = unsafe {
            CreateIcon(
                null_mut(),
                size,
                size,
                1,
                32,
                mask.as_ptr(),
                pixels.as_ptr(),
            )
        };
        if icon.is_null() {
            bail!(std::io::Error::last_os_error());
        }

        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = 1;
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        data.uCallbackMessage = CALLBACK;
        data.hIcon = icon;
        for (slot, unit) in data.szTip.iter_mut().zip("Atrix".encode_utf16()) {
            *slot = unit;
        }
        if unsafe { Shell_NotifyIconW(NIM_ADD, &data) } == 0 {
            bail!("the shell refused the tray icon");
        }
        let restart = unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) };
        STATE.set(Some(State {
            data,
            restart,
            quit,
        }));
        started();

        let mut message: MSG = unsafe { std::mem::zeroed() };
        while unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } > 0 {
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }

        STATE.set(None);
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &data);
            DestroyIcon(icon);
            DestroyWindow(hwnd);
        }

        Ok(())
    }

    unsafe extern "system" fn procedure(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == CALLBACK {
            match lparam as u32 {
                WM_LBUTTONUP => super::show(),
                WM_RBUTTONUP | WM_CONTEXTMENU => menu(hwnd),
                _ => {}
            }
            return 0;
        }
        let restarted = STATE.with_borrow(|state| {
            let state = state.as_ref().filter(|state| state.restart == message)?;
            unsafe { Shell_NotifyIconW(NIM_ADD, &state.data) };

            Some(())
        });
        if restarted.is_some() {
            return 0;
        }

        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    fn menu(hwnd: HWND) {
        let (open, quit) = (wide("Open Atrix"), wide("Quit Atrix"));
        let mut at = POINT { x: 0, y: 0 };
        let picked = unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            AppendMenuW(menu, MF_STRING, OPEN as usize, open.as_ptr());
            AppendMenuW(menu, MF_STRING, QUIT as usize, quit.as_ptr());
            GetCursorPos(&mut at);
            // the menu never closes on an outside click unless the owner is foreground first
            SetForegroundWindow(hwnd);
            let picked = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                at.x,
                at.y,
                0,
                hwnd,
                null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);

            picked
        };

        match picked {
            OPEN => super::show(),
            QUIT => STATE.with_borrow(|state| {
                if let Some(state) = state {
                    (state.quit)();
                }
            }),
            _ => {}
        }
    }
}

#[cfg(not(windows))]
fn run(quit: impl Fn() + Send + Sync + 'static, ready: &Sender<Stop>) -> anyhow::Result<()> {
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let open = MenuItem::new("Open Atrix", true, None);
    let quitting = MenuItem::new("Quit Atrix", true, None);
    let menu = Menu::with_items(&[&open, &quitting])?;
    let _tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("Atrix")
        .with_icon(Icon::from_rgba(glyph()?, SIZE, SIZE)?)
        .build()?;
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let _ = ready.send(Some(stop));

    let (opening, quitting) = (open.id().clone(), quitting.id().clone());
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
        if event.id == opening {
            show();
        } else if event.id == quitting {
            quit();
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

fn glyph() -> anyhow::Result<Vec<u8>> {
    let logo = image::load_from_memory(include_bytes!("../atrix.png"))?;

    Ok(logo
        .resize_exact(SIZE, SIZE, image::imageops::FilterType::Lanczos3)
        .to_rgba8()
        .into_raw())
}
