use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsIconic, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
};

// gpui registers every window under this class name
const CLASS: &str = "Zed::Window";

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

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}
