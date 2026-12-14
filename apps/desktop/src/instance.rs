use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, RECT};
use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetClassNameW, GetWindowRect, GetWindowThreadProcessId,
    HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsWindowVisible, SW_RESTORE, SW_SHOW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos,
    ShowWindow,
};
use windows_sys::core::BOOL;

// gpui registers every window under this class name
const CLASS: &str = "Zed::Window";

const OFFSCREEN: i32 = -20000;

const LOCK: &str = if cfg!(debug_assertions) {
    "Local\\AtrixDevWindow"
} else {
    "Local\\AtrixWindow"
};

pub fn claim() -> bool {
    let name = wide(LOCK);
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };

    handle.is_null() || unsafe { GetLastError() } != ERROR_ALREADY_EXISTS
}

pub fn raise() -> bool {
    let (class, title) = (wide(CLASS), wide(atrix_ui::TITLE));
    let window = unsafe { FindWindowW(class.as_ptr(), title.as_ptr()) };
    if window.is_null() {
        return false;
    }

    unsafe {
        let shown = if IsIconic(window) != 0 {
            SW_RESTORE
        } else {
            SW_SHOW
        };
        ShowWindow(window, shown);
        SetForegroundWindow(window);
    }

    true
}

pub fn topmost(window: &gpui_kit::Window, on: bool) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };

    unsafe {
        SetWindowPos(
            handle.hwnd.get() as HWND,
            after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

pub fn park() {
    unsafe { EnumWindows(Some(hide), 0) };
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(30));
            unsafe { EnumWindows(Some(hide), 0) };
        }
    });
}

unsafe extern "system" fn hide(window: HWND, _: LPARAM) -> BOOL {
    let mut owner = 0;
    unsafe { GetWindowThreadProcessId(window, &mut owner) };
    if owner != unsafe { GetCurrentProcessId() } {
        return 1;
    }
    let mut class = [0u16; 64];
    let length = unsafe { GetClassNameW(window, class.as_mut_ptr(), class.len() as i32) };
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetWindowRect(window, &mut rect) };
    let ours = String::from_utf16_lossy(&class[..length.max(0) as usize]) == CLASS;
    let shown = unsafe { IsWindowVisible(window) } != 0;
    if ours && (!shown || rect.left > OFFSCREEN) {
        unsafe {
            SetWindowPos(
                window,
                std::ptr::null_mut(),
                OFFSCREEN,
                0,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
    }

    1
}
