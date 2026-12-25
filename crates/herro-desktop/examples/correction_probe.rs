//! Read the production adapter only while our local fixture owns the foreground.
use herro_desktop::windows::target::Targeter;
use serde_json::json;
use std::{thread, time::Duration};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    UI::{
        Input::KeyboardAndMouse::{MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, mouse_event},
        WindowsAndMessaging::*,
    },
};

fn main() -> Result<(), String> {
    if let Some(raw) = std::env::args().nth(1) {
        let value = raw.parse::<usize>().map_err(|e| e.to_string())?;
        let owned = HWND(value as *mut _);
        let mut title = [0u16; 512];
        // SAFETY: only activate the explicitly supplied owned fixture window.
        let length = unsafe { GetWindowTextW(owned, &mut title) };
        if !String::from_utf16_lossy(&title[..length.max(0) as usize])
            .starts_with("Herro correction test")
        {
            return Err("refusing to activate a non-fixture window".into());
        }
        unsafe {
            let _ = ShowWindow(owned, SW_RESTORE);
            let _ = SetForegroundWindow(owned);
            if GetForegroundWindow() != owned {
                SetWindowPos(
                    owned,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                )
                .map_err(|e| e.to_string())?;
                let mut rect = RECT::default();
                GetWindowRect(owned, &mut rect).map_err(|e| e.to_string())?;
                let mut original = POINT::default();
                GetPhysicalCursorPos(&mut original).map_err(|e| e.to_string())?;
                let point = POINT {
                    x: rect.left + 400,
                    y: rect.top + 18,
                };
                SetPhysicalCursorPos(point.x, point.y).map_err(|e| e.to_string())?;
                if GetAncestor(WindowFromPoint(point), GA_ROOT) == owned {
                    mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
                    mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
                }
                let _ = SetPhysicalCursorPos(original.x, original.y);
                let _ = SetWindowPos(
                    owned,
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE,
                );
            }
        }
    }
    let targeter = Targeter::new()?;
    for _ in 0..8 {
        let mut title = [0u16; 512];
        // SAFETY: query the borrowed foreground HWND into an initialized buffer.
        let length = unsafe { GetWindowTextW(GetForegroundWindow(), &mut title) };
        if String::from_utf16_lossy(&title[..length.max(0) as usize])
            .starts_with("Herro correction test")
        {
            let context = targeter.dispatch("writing_context", &json!({}))?;
            let learning = targeter.dispatch("correction_context", &json!({}))?;
            println!("{}", json!({"original":context,"learning":learning}));
        } else {
            eprintln!("Owned fixture is not foreground; no field read");
        }
        thread::sleep(Duration::from_secs(1));
    }
    Ok(())
}
