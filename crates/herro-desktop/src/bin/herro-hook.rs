//! Isolated native keyboard/mouse hooks. Stdout is a bounded JSON event stream.
//! All hook state and HHOOKs belong to this thread; callbacks never wait on I/O.
use herro_core::hotkey::{
    ALTGR_FAKE_CTRL_SCAN, DUMMY_VK, HEAL_KEYS, HookEvent, Hotkey, HotkeyState, VK_LCTRL, VK_LWIN,
    VK_RALT, VK_RCTRL, VK_RWIN, VK_XBUTTON1, VK_XBUTTON2,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread;
use std::time::Instant;
use windows::Win32::Foundation::{CloseHandle, HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetCurrentThreadId, INFINITE, OpenProcess,
    PROCESS_SYNCHRONIZE, SetPriorityClass, WaitForSingleObject,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HHOOK, KBDLLHOOKSTRUCT, KillTimer, MSG,
    MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW,
    TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_QUIT, WM_TIMER,
    WM_XBUTTONDOWN, WM_XBUTTONUP,
};

const COMMAND_MESSAGE: u32 = WM_APP + 1;
const MOUSE_MESSAGE: u32 = WM_APP + 2;
const INPUT_TAG: usize = 0x4845_5252;
const MAX_COMMAND: usize = 65_536;

enum Out {
    Event(HookEvent, bool),
    Ready,
    Error(String),
    Healed(u16),
}

enum Injection {
    MaskMenu,
    Release(u16),
}

struct Runtime {
    dictation: HotkeyState,
    restore: Option<HotkeyState>,
    output: SyncSender<Out>,
    injection: SyncSender<Injection>,
    failed: Arc<AtomicBool>,
    started: Instant,
    healed: BTreeMap<u16, f64>,
    thread_id: u32,
}

thread_local! {
    static RUNTIME: RefCell<Option<Runtime>> = const { RefCell::new(None) };
}

fn post(thread_id: u32, message: u32) {
    // SAFETY: the message queue is initialized before the thread id is shared;
    // messages carry no pointers and remain valid if posting races with exit.
    let _ = unsafe { PostThreadMessageW(thread_id, message, WPARAM(0), LPARAM(0)) };
}

fn physical_down(vk: u16) -> bool {
    // SAFETY: GetAsyncKeyState accepts an integer virtual-key code and owns no
    // resources. The caller uses this for other keys, not the current callback.
    unsafe { GetAsyncKeyState(i32::from(vk)) < 0 }
}

impl Runtime {
    fn fail_open(&mut self) {
        self.failed.store(true, Ordering::Release);
        self.dictation.enabled = false;
        self.dictation.cancel_capture();
        self.dictation.reset();
        if let Some(restore) = self.restore.as_mut() {
            restore.enabled = false;
            restore.reset();
        }
        post(self.thread_id, WM_QUIT);
    }

    fn emit(&mut self, event: Out) -> bool {
        match self.output.try_send(event) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                self.fail_open();
                false
            }
        }
    }

    fn handle(&mut self, msg: u32, vk: u16, scan: u32) -> bool {
        if self.failed.load(Ordering::Acquire) {
            return false;
        }
        let now = self.started.elapsed().as_secs_f64();
        let capturing = self.dictation.is_capturing();
        if matches!(msg, 0x100 | 0x104)
            && !capturing
            && vk != DUMMY_VK
            && !(vk == VK_LCTRL && scan == ALTGR_FAKE_CTRL_SCAN)
        {
            self.dictation.prune(vk, physical_down);
            if let Some(restore) = self.restore.as_mut() {
                restore.prune(vk, physical_down);
            }
        }
        let result = self.dictation.handle(msg, vk, scan, now);
        let mut suppress = result.suppress;
        let mut mask_menu = result.mask_menu;
        for event in result.events {
            if !self.emit(Out::Event(event, false)) {
                return false;
            }
        }
        if !capturing {
            let restore_result = self
                .restore
                .as_mut()
                .map(|state| state.handle(msg, vk, scan, now));
            if let Some(result) = restore_result {
                suppress |= result.suppress;
                mask_menu |= result.mask_menu;
                for event in result.events {
                    if !self.emit(Out::Event(event, true)) {
                        return false;
                    }
                }
            }
        }
        if mask_menu && self.injection.try_send(Injection::MaskMenu).is_err() {
            self.fail_open();
            return false;
        }
        if capturing != self.dictation.is_capturing() {
            post(self.thread_id, MOUSE_MESSAGE);
        }
        suppress
    }
}

unsafe extern "system" fn keyboard_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: Windows supplies a valid KBDLLHOOKSTRUCT for HC_ACTION, alive
        // only during this callback. It is copied before invoking owned logic.
        let data = unsafe { *(lp.0 as *const KBDLLHOOKSTRUCT) };
        if data.dwExtraInfo != INPUT_TAG {
            let suppress = std::panic::catch_unwind(|| {
                RUNTIME.with(|runtime| {
                    let Ok(mut borrow) = runtime.try_borrow_mut() else {
                        return false;
                    };
                    borrow.as_mut().is_some_and(|state| {
                        state.handle(wp.0 as u32, data.vkCode as u16, data.scanCode)
                    })
                })
            })
            .unwrap_or(false);
            if suppress {
                return LRESULT(1);
            }
        }
    }
    // SAFETY: pass the unchanged callback values to the next hook. No hook
    // handle is required for CallNextHookEx's ignored first argument.
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

unsafe extern "system" fn mouse_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && matches!(wp.0 as u32, WM_XBUTTONDOWN | WM_XBUTTONUP) {
        // SAFETY: Windows supplies MSLLHOOKSTRUCT for this hook; only its copied
        // key/button metadata is retained and no pointer leaves the callback.
        let data = unsafe { *(lp.0 as *const MSLLHOOKSTRUCT) };
        if data.dwExtraInfo != INPUT_TAG {
            let vk = if data.mouseData >> 16 == 1 {
                VK_XBUTTON1
            } else {
                VK_XBUTTON2
            };
            let msg = if wp.0 as u32 == WM_XBUTTONDOWN {
                0x100
            } else {
                0x101
            };
            let suppress = std::panic::catch_unwind(|| {
                RUNTIME.with(|runtime| {
                    let Ok(mut borrow) = runtime.try_borrow_mut() else {
                        return false;
                    };
                    borrow
                        .as_mut()
                        .is_some_and(|state| state.handle(msg, vk, 0))
                })
            })
            .unwrap_or(false);
            if suppress {
                return LRESULT(1);
            }
        }
    }
    // SAFETY: unchanged callback values are forwarded to the next hook.
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

fn input(vk: u16, up: bool) -> INPUT {
    let extended = matches!(vk, VK_RCTRL | VK_RALT | VK_LWIN | VK_RWIN);
    let mut flags = if up {
        KEYEVENTF_KEYUP
    } else {
        Default::default()
    };
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                // SAFETY: pure mapping from a known virtual-key code.
                wScan: unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) } as u16,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: INPUT_TAG,
            },
        },
    }
}

fn injection_thread(
    receiver: Receiver<Injection>,
    output: SyncSender<Out>,
    failed: Arc<AtomicBool>,
    thread_id: u32,
) {
    for injection in receiver {
        let (inputs, healed) = match injection {
            Injection::MaskMenu => (vec![input(DUMMY_VK, false), input(DUMMY_VK, true)], None),
            Injection::Release(vk) => (vec![input(vk, true)], Some(vk)),
        };
        // SAFETY: initialized INPUT values live through this call and its exact
        // ABI size is supplied. Work stays off the callback/message-loop thread:
        // another application's slow hook cannot make ours wait on SendInput.
        let count = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        let event = if count as usize != inputs.len() {
            Some(Out::Error(
                "Input helper could not finish a modifier recovery action".into(),
            ))
        } else {
            healed.map(Out::Healed)
        };
        if event.is_some_and(|event| output.try_send(event).is_err()) {
            failed.store(true, Ordering::Release);
            post(thread_id, WM_QUIT);
            break;
        }
    }
}

struct Hook(HHOOK);
impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: this unique owner unhooks on the installing/message-loop
        // thread before its Runtime is released; no callback state outlives it.
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

fn sync_mouse(mouse: &mut Option<Hook>, module: HINSTANCE) -> Result<(), String> {
    let needed = RUNTIME.with(|runtime| {
        runtime.borrow().as_ref().is_some_and(|state| {
            state.dictation.needs_mouse()
                || state.restore.as_ref().is_some_and(HotkeyState::needs_mouse)
        })
    });
    if needed && mouse.is_none() {
        // SAFETY: callback has process-static code and current-thread-owned
        // state; this HHOOK is uniquely retained until unhooked on this thread.
        let hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), Some(module), 0) }
            .map_err(|error| format!("install mouse hook: {error}"))?;
        *mouse = Some(Hook(hook));
    } else if !needed {
        *mouse = None;
    }
    Ok(())
}

fn command(value: &Value) -> Result<bool, String> {
    RUNTIME.with(|runtime| {
        let mut borrow = runtime.borrow_mut();
        let state = borrow.as_mut().ok_or("hook runtime unavailable")?;
        let name = value["cmd"].as_str().unwrap_or("");
        let spec = value["spec"]
            .as_str()
            .or(value["hotkey"].as_str())
            .unwrap_or("");
        match name {
            "set" | "hotkey" => state.dictation.set_hotkey(Hotkey::parse(spec)?),
            "restore" => {
                let enabled = state
                    .restore
                    .as_ref()
                    .map_or(state.dictation.enabled, |current| current.enabled);
                state.restore = if spec.is_empty() {
                    None
                } else {
                    let mut restore = HotkeyState::new(Hotkey::parse(spec)?);
                    restore.enabled = enabled;
                    Some(restore)
                };
            }
            "enabled" => {
                let enabled = value["value"]
                    .as_bool()
                    .ok_or("enabled.value must be boolean")?;
                if value["target"].as_str() == Some("restore") {
                    if let Some(restore) = state.restore.as_mut() {
                        restore.enabled = enabled;
                        restore.reset();
                    }
                } else {
                    state.dictation.enabled = enabled;
                    if !enabled {
                        state.dictation.reset();
                    }
                    if let Some(restore) = state.restore.as_mut() {
                        restore.enabled = enabled;
                        if !enabled {
                            restore.reset();
                        }
                    }
                }
            }
            "reset" => {
                state.dictation.reset();
                if let Some(restore) = state.restore.as_mut() {
                    restore.reset();
                }
            }
            "capture" => {
                state.dictation.capture();
                if let Some(restore) = state.restore.as_mut() {
                    restore.reset();
                }
            }
            "cancel_capture" => state.dictation.cancel_capture(),
            "quit" => return Ok(false),
            _ => return Err(format!("unknown hook command {name:?}")),
        }
        Ok(true)
    })
}

fn heal() {
    RUNTIME.with(|runtime| {
        let mut borrow = runtime.borrow_mut();
        let Some(state) = borrow.as_mut() else { return };
        if state.failed.load(Ordering::Acquire) {
            post(state.thread_id, WM_QUIT);
            return;
        }
        let now = state.started.elapsed().as_secs_f64();
        let mut last_event = state.dictation.last_event.clone();
        if let Some(restore) = state.restore.as_ref() {
            for (&vk, &event) in &restore.last_event {
                if last_event
                    .get(&vk)
                    .is_none_or(|current| event.1 > current.1)
                {
                    last_event.insert(vk, event);
                }
            }
        }
        for vk in HEAL_KEYS {
            let Some(&(down, at)) = last_event.get(&vk) else {
                continue;
            };
            if down
                || now - at < 1.0
                || state.healed.get(&vk).is_some_and(|at| now - at < 5.0)
                || !physical_down(vk)
            {
                continue;
            }
            if state.injection.try_send(Injection::Release(vk)).is_ok() {
                // Rate-limit attempts while the worker performs the actual
                // recovery. Successful releases are reported by that worker.
                state.healed.insert(vk, now);
            } else {
                state.fail_open();
                return;
            }
        }
    });
}

fn event_json(event: Out) -> Option<Value> {
    Some(match event {
        Out::Ready => json!({"ev":"ready","pid":std::process::id(),"protocol":1,"enabled":false}),
        Out::Error(error) => json!({"ev":"error","error":error}),
        Out::Healed(vk) => json!({"ev":"healed","vk":vk}),
        Out::Event(event, true) => match event {
            HookEvent::Start => json!({"ev":"action","action":"restore"}),
            _ => return None,
        },
        Out::Event(event, false) => match event {
            HookEvent::Start => json!({"ev":"start"}),
            HookEvent::Stop => json!({"ev":"stop"}),
            HookEvent::Cancel { quiet } => json!({"ev":"cancel","quiet":quiet}),
            HookEvent::Lock => json!({"ev":"lock"}),
            HookEvent::Held { value } => json!({"ev":"held","value":value}),
            HookEvent::Capture { keys, done } => json!({"ev":"capture","keys":keys,"done":done}),
        },
    })
}

fn read_command(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(if line.is_empty() { None } else { Some(line) });
        }
        let end = available
            .iter()
            .position(|&byte| byte == b'\n')
            .map(|at| at + 1);
        let count = end.unwrap_or(available.len());
        if line.len() + count > MAX_COMMAND {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "hook command exceeds 64 KiB",
            ));
        }
        line.extend_from_slice(&available[..count]);
        reader.consume(count);
        if end.is_some() {
            return Ok(Some(line));
        }
    }
}

fn output_thread(receiver: Receiver<Out>, failed: Arc<AtomicBool>, thread_id: u32) {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    for event in receiver {
        let Some(value) = event_json(event) else {
            continue;
        };
        if serde_json::to_writer(&mut output, &value).is_err()
            || output.write_all(b"\n").is_err()
            || output.flush().is_err()
        {
            failed.store(true, Ordering::Release);
            post(thread_id, WM_QUIT);
            break;
        }
    }
}

fn run(hotkey: Hotkey, restore: Option<Hotkey>, parent: Option<u32>) -> Result<(), String> {
    // SAFETY: create the current thread's message queue before publishing its
    // ID; MSG points to initialized stack storage and no HWND is accessed.
    let thread_id = unsafe { GetCurrentThreadId() };
    let mut message = MSG::default();
    unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
    }
    // SAFETY: the pseudo-handle refers to this process and is not closed.
    let _ = unsafe { SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS) };
    let (output_tx, output_rx) = sync_channel(512);
    let (commands_tx, commands_rx) = sync_channel::<Value>(128);
    let (injection_tx, injection_rx) = sync_channel(32);
    let failed = Arc::new(AtomicBool::new(false));
    let writer_failed = failed.clone();
    thread::spawn(move || output_thread(output_rx, writer_failed, thread_id));
    let injection_output = output_tx.clone();
    let injection_failed = failed.clone();
    thread::spawn(move || {
        injection_thread(injection_rx, injection_output, injection_failed, thread_id)
    });
    let reader_failed = failed.clone();
    thread::spawn(move || {
        let stdin = io::stdin();
        let mut reader = stdin.lock();
        while let Ok(Some(line)) = read_command(&mut reader) {
            let Ok(value) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            if commands_tx.try_send(value).is_err() {
                reader_failed.store(true, Ordering::Release);
                break;
            }
            post(thread_id, COMMAND_MESSAGE);
        }
        reader_failed.store(true, Ordering::Release);
        post(thread_id, WM_QUIT);
    });
    if let Some(pid) = parent {
        let parent_failed = failed.clone();
        thread::spawn(move || {
            // SAFETY: synchronization-only handle is opened, waited on and
            // uniquely closed on this watchdog thread. No raw handle is shared.
            unsafe {
                if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                    let _ = WaitForSingleObject(handle, INFINITE);
                    let _ = CloseHandle(handle);
                }
            }
            parent_failed.store(true, Ordering::Release);
            post(thread_id, WM_QUIT);
        });
    }
    let mut dictation = HotkeyState::new(hotkey);
    dictation.enabled = false;
    let restore = restore.map(|hotkey| {
        let mut state = HotkeyState::new(hotkey);
        state.enabled = false;
        state
    });
    RUNTIME.with(|runtime| {
        *runtime.borrow_mut() = Some(Runtime {
            dictation,
            restore,
            output: output_tx.clone(),
            injection: injection_tx,
            failed: failed.clone(),
            started: Instant::now(),
            healed: BTreeMap::new(),
            thread_id,
        })
    });
    // SAFETY: current executable module remains loaded for the entire process.
    let module = HINSTANCE(
        unsafe { GetModuleHandleW(None) }
            .map_err(|error| format!("current module: {error}"))?
            .0,
    );
    // SAFETY: callback has static code; Runtime and its HHOOK are owned by this
    // message-loop thread and stay alive until after unhooking during teardown.
    let keyboard = Hook(
        unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), Some(module), 0) }
            .map_err(|error| format!("install keyboard hook: {error}"))?,
    );
    let mut mouse = None;
    sync_mouse(&mut mouse, module)?;
    // SAFETY: timer posts WM_TIMER to this thread; no callback or pointer crosses
    // thread boundaries. Its ID is retained and removed before Runtime teardown.
    let timer = unsafe { SetTimer(None, 0, 250, None) };
    if timer == 0 {
        return Err("start modifier watchdog timer".to_owned());
    }
    let _ = output_tx.try_send(Out::Ready);
    loop {
        // SAFETY: valid MSG stack storage; this thread owns the queue and hooks.
        let result = unsafe { GetMessageW(&mut message, None, 0, 0) }.0;
        if result <= 0 {
            break;
        }
        if message.message == COMMAND_MESSAGE {
            while let Ok(value) = commands_rx.try_recv() {
                match command(&value) {
                    Ok(true) => {}
                    Ok(false) => post(thread_id, WM_QUIT),
                    Err(error) => {
                        let _ = output_tx.try_send(Out::Error(error));
                    }
                }
            }
            sync_mouse(&mut mouse, module)?;
        } else if message.message == MOUSE_MESSAGE {
            sync_mouse(&mut mouse, module)?;
        } else if message.message == WM_TIMER {
            heal();
        } else {
            // SAFETY: forwarding a valid queue message on its owner thread.
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
    failed.store(true, Ordering::Release);
    // SAFETY: timer is owned by this thread and no callback references it.
    let _ = unsafe { KillTimer(None, timer) };
    drop(mouse);
    drop(keyboard);
    RUNTIME.with(|runtime| *runtime.borrow_mut() = None);
    Ok(())
}

fn main() {
    let mut spec = "163".to_owned();
    let mut restore_spec = String::new();
    let mut parent = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--hotkey" => spec = args.next().unwrap_or_default(),
            "--restore" => restore_spec = args.next().unwrap_or_default(),
            "--parent" => parent = args.next().and_then(|value| value.parse::<u32>().ok()),
            "--self-test" => {
                let mut state = HotkeyState::new(Hotkey::parse("6").expect("fixed shortcut"));
                let start = state.handle(0x100, 6, 0, 1000.0);
                let stop = state.handle(0x101, 6, 0, 1001.0);
                let ok = start.suppress
                    && stop.suppress
                    && start.events.contains(&HookEvent::Start)
                    && stop.events.contains(&HookEvent::Stop);
                println!(
                    "{}",
                    json!({"ok":ok,"native_hooks_installed":false,"protocol":1})
                );
                std::process::exit(if ok { 0 } else { 1 });
            }
            _ => {
                eprintln!("unknown hook argument {arg:?}");
                std::process::exit(2);
            }
        }
    }
    let result = Hotkey::parse(&spec).and_then(|hotkey| {
        let restore = if restore_spec.is_empty() {
            None
        } else {
            Some(Hotkey::parse(&restore_spec)?)
        };
        run(hotkey, restore, parent)
    });
    if let Err(error) = result {
        eprintln!("Herro hook helper: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_runtime(test: impl FnOnce()) {
        let (output, _receiver) = sync_channel(512);
        let (injection, _injection_receiver) = sync_channel(32);
        let mut dictation = HotkeyState::new(Hotkey::parse("6").unwrap());
        dictation.enabled = false;
        RUNTIME.with(|runtime| {
            *runtime.borrow_mut() = Some(Runtime {
                dictation,
                restore: None,
                output,
                injection,
                failed: Arc::new(AtomicBool::new(false)),
                started: Instant::now(),
                healed: BTreeMap::new(),
                thread_id: 0,
            });
        });
        test();
        RUNTIME.with(|runtime| *runtime.borrow_mut() = None);
    }

    #[test]
    fn command_reader_is_bounded_and_handles_partial_final_line() {
        let mut reader = io::Cursor::new(b"{\"cmd\":\"quit\"}\n{\"cmd\":\"reset\"}".to_vec());
        assert_eq!(
            read_command(&mut reader).unwrap().unwrap(),
            b"{\"cmd\":\"quit\"}\n"
        );
        assert_eq!(
            read_command(&mut reader).unwrap().unwrap(),
            b"{\"cmd\":\"reset\"}"
        );
        assert!(read_command(&mut reader).unwrap().is_none());
        let mut oversized = io::Cursor::new(vec![b'a'; MAX_COMMAND + 1]);
        assert_eq!(
            read_command(&mut oversized).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn output_events_preserve_protocol_and_separate_restore_action() {
        assert_eq!(
            event_json(Out::Event(HookEvent::Held { value: true }, false)),
            Some(json!({"ev":"held","value":true}))
        );
        assert_eq!(
            event_json(Out::Event(HookEvent::Start, true)),
            Some(json!({"ev":"action","action":"restore"}))
        );
        assert!(event_json(Out::Event(HookEvent::Stop, true)).is_none());
        assert_eq!(
            event_json(Out::Event(
                HookEvent::Capture {
                    keys: vec![162, 6],
                    done: true
                },
                false
            )),
            Some(json!({"ev":"capture","keys":[162,6],"done":true}))
        );
    }

    #[test]
    fn configuration_requires_enable_and_preserves_failed_update() {
        with_runtime(|| {
            RUNTIME.with(|runtime| assert!(!runtime.borrow().as_ref().unwrap().dictation.enabled));
            assert!(command(&json!({"cmd":"enabled","value":true})).unwrap());
            assert!(command(&json!({"cmd":"restore","hotkey":"17+18+8"})).unwrap());
            RUNTIME.with(|runtime| {
                assert!(
                    runtime
                        .borrow()
                        .as_ref()
                        .unwrap()
                        .restore
                        .as_ref()
                        .unwrap()
                        .enabled
                )
            });
            assert!(command(&json!({"cmd":"set","hotkey":"0"})).is_err());
            RUNTIME.with(|runtime| {
                assert_eq!(
                    runtime
                        .borrow()
                        .as_ref()
                        .unwrap()
                        .dictation
                        .hotkey
                        .to_string(),
                    "6"
                )
            });
            assert!(command(&json!({"cmd":"enabled","value":false})).unwrap());
            RUNTIME.with(|runtime| {
                let borrow = runtime.borrow();
                let state = borrow.as_ref().unwrap();
                assert!(!state.dictation.enabled);
                assert!(!state.restore.as_ref().unwrap().enabled);
            });
            assert!(!command(&json!({"cmd":"quit"})).unwrap());
        });
    }

    #[test]
    fn shortcut_capture_and_reconfiguration_do_not_install_hooks() {
        with_runtime(|| {
            command(&json!({"cmd":"capture"})).unwrap();
            RUNTIME.with(|runtime| {
                assert!(runtime.borrow().as_ref().unwrap().dictation.is_capturing())
            });
            command(&json!({"cmd":"cancel_capture"})).unwrap();
            command(&json!({"cmd":"hotkey","spec":"17+5"})).unwrap();
            RUNTIME.with(|runtime| {
                let borrow = runtime.borrow();
                let state = borrow.as_ref().unwrap();
                assert!(!state.dictation.is_capturing());
                assert_eq!(state.dictation.hotkey.label(), "Ctrl + Mouse Back");
            });
            command(&json!({"cmd":"restore","spec":""})).unwrap();
            RUNTIME.with(|runtime| assert!(runtime.borrow().as_ref().unwrap().restore.is_none()));
        });
    }
}
