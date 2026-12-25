//! macOS versions of the services in `windows/`, with the same names and the
//! same results, so the coordinator and its safety checks need no changes.
//! A window's `hwnd` here is its macOS window number.
pub mod check;
pub mod clipboard;
pub mod ffi;
pub mod keys;
mod kit;
pub mod mute;
mod pages;
pub mod spell;
pub mod target;
mod toast;
pub mod ui;
mod window;

pub fn dpi_awareness() -> i32 {
    0
}

pub fn foreground_hwnd() -> u64 {
    target::foreground_window()
}

pub fn modifiers_held() -> bool {
    // SAFETY: reads the current hardware key state and owns nothing.
    let flags = unsafe { ffi::CGEventSourceFlagsState(ffi::HID_STATE) };
    flags & (ffi::FLAG_SHIFT | ffi::FLAG_CONTROL | ffi::FLAG_OPTION | ffi::FLAG_COMMAND) != 0
}
