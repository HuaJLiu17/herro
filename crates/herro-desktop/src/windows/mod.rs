//! Thread-affine Windows integrations; plain snapshots cross boundaries.
pub mod clipboard;
pub mod mute;
pub mod spell;
pub mod target;

pub fn dpi_awareness() -> i32 {
    #[cfg(windows)]
    // SAFETY: Read-only query of the calling thread's inherited DPI context.
    unsafe {
        use windows::Win32::UI::HiDpi::{
            GetAwarenessFromDpiAwarenessContext, GetThreadDpiAwarenessContext,
        };
        GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext()).0
    }
    #[cfg(not(windows))]
    {
        0
    }
}

pub fn foreground_hwnd() -> u64 {
    #[cfg(windows)]
    // SAFETY: Borrowed current HWND is only converted to an opaque identity.
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow().0 as usize as u64
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// Physical modifier state is checked outside low-level callbacks, immediately
/// before a queued paste/restore is permitted to reach the input service.
pub fn modifiers_held() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        // SAFETY: GetAsyncKeyState reads process-independent key state; these
        // values are documented physical Ctrl/Alt/Shift/Win virtual-key codes.
        unsafe {
            [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0x5B, 0x5C]
                .iter()
                .any(|k| GetAsyncKeyState(*k) < 0)
        }
    }
    #[cfg(not(windows))]
    false
}
