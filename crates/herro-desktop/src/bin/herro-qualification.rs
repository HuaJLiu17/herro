//! Opt-in Windows qualification in owned temporary editor windows and profiles.
//! No keyboard input is sent unless the foreground window belongs to this process.
use herro_desktop::{
    audio, settings,
    windows::{clipboard::ClipboardService, target::Targeter},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::os::windows::process::CommandExt;
use std::{
    collections::VecDeque,
    fs,
    io::{BufRead, BufReader, Read, Write},
    mem::size_of,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, RECT, WPARAM},
        System::{
            Com::IDataObject,
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard,
                RegisterClipboardFormatW, SetClipboardData,
            },
            LibraryLoader::GetModuleHandleW,
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{
                OleFlushClipboard, OleGetClipboard, OleInitialize, OleSetClipboard, OleUninitialize,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{
                INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
                MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, SendInput, SetFocus, VIRTUAL_KEY,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn hwnd(n: u64) -> HWND {
    HWND(n as usize as *mut _)
}
fn num(h: HWND) -> u64 {
    h.0 as usize as u64
}
fn native_error(operation: &str, error: impl std::fmt::Display) -> String {
    format!("{operation}: {error}")
}
fn file_hash(path: &Path) -> Result<String, String> {
    let data = fs::read(path).map_err(|e| format!("hash {}: {e}", path.display()))?;
    Ok(format!("{:x}", Sha256::digest(data)))
}

fn pump_wait(duration: Duration) {
    let until = Instant::now() + duration;
    while Instant::now() < until {
        // SAFETY: Dispatch only this thread's queued messages. This is required
        // when the qualification driver's OLE STA serves clipboard/UIA traffic.
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        std::thread::sleep(
            Duration::from_millis(5).min(until.saturating_duration_since(Instant::now())),
        );
    }
}

enum WindowCommand {
    Focus(usize, mpsc::Sender<Result<(), String>>),
    FocusParentPointer(usize, mpsc::Sender<Result<[i32; 4], String>>),
    Set(usize, String, mpsc::Sender<Result<(), String>>),
    Read(usize, mpsc::Sender<String>),
    Selection(usize, mpsc::Sender<(u32, u32)>),
    Close,
}
static DELIVERED_XBUTTON_EVENTS: AtomicUsize = AtomicUsize::new(0);
static OBSERVED_XBUTTON_EVENTS: AtomicUsize = AtomicUsize::new(0);
static OWNED_TEST_TOP: AtomicU64 = AtomicU64::new(0);
unsafe extern "system" fn mouse_observer(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && (wp.0 as u32 == WM_XBUTTONDOWN || wp.0 as u32 == WM_XBUTTONUP) {
        // SAFETY: Windows owns this callback argument for the callback lifetime.
        // Count only side-button events over the foreground owned test window.
        // Never suppress, allocate, wait, write pipes or record user coordinates.
        let data = unsafe { &*(lp.0 as *const MSLLHOOKSTRUCT) };
        let expected = OWNED_TEST_TOP.load(Ordering::Relaxed);
        if expected != 0
            && data.mouseData >> 16 == 2
            && unsafe {
                num(GetForegroundWindow()) == expected
                    && num(GetAncestor(WindowFromPhysicalPoint(data.pt), GA_ROOT)) == expected
            }
        {
            OBSERVED_XBUTTON_EVENTS.fetch_add(1, Ordering::Relaxed);
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}
unsafe extern "system" fn editor_proc(
    window: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    if message == WM_XBUTTONDOWN || message == WM_XBUTTONUP {
        DELIVERED_XBUTTON_EVENTS.fetch_add(1, Ordering::Relaxed);
    }
    // SAFETY: Every test edit installs its exact previous WNDPROC in user data
    // before the owner's message pump runs. That procedure remains registered
    // by the system for the lifetime of this standard EDIT control.
    let previous = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) };
    if previous == 0 {
        return unsafe { DefWindowProcW(window, message, wp, lp) };
    }
    let previous: WNDPROC = if previous == 0 {
        None
    } else {
        Some(unsafe {
            std::mem::transmute::<
                isize,
                unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
            >(previous)
        })
    };
    unsafe { CallWindowProcW(previous, window, message, wp, lp) }
}
struct Editors {
    top: u64,
    tx: mpsc::Sender<WindowCommand>,
    thread: Option<thread::JoinHandle<()>>,
}
unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    if message == WM_XBUTTONDOWN || message == WM_XBUTTONUP {
        DELIVERED_XBUTTON_EVENTS.fetch_add(1, Ordering::Relaxed);
    }
    if message == WM_DESTROY {
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(window, message, wp, lp) }
}
impl Editors {
    fn new() -> Result<Self, String> {
        let (tx, rx) = mpsc::channel();
        let (ready, wait) = mpsc::channel();
        let handle = thread::spawn(move || {
            let result = (|| -> Result<(HWND, Vec<HWND>), String> {
                // SAFETY: All windows are created, pumped and destroyed on this owner thread.
                unsafe {
                    let instance =
                        GetModuleHandleW(None).map_err(|e| native_error("module handle", e))?;
                    let class = wide(&format!("HerroQualification{}", std::process::id()));
                    let wc = WNDCLASSW {
                        lpfnWndProc: Some(window_proc),
                        hInstance: instance.into(),
                        lpszClassName: PCWSTR(class.as_ptr()),
                        ..Default::default()
                    };
                    if RegisterClassW(&wc) == 0 {
                        return Err("register qualification window class failed".into());
                    }
                    let top = CreateWindowExW(
                        WINDOW_EX_STYLE::default(),
                        PCWSTR(class.as_ptr()),
                        w!("Herro Rust qualification: temporary test editor"),
                        WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                        120,
                        120,
                        820,
                        470,
                        None,
                        None,
                        Some(instance.into()),
                        None,
                    )
                    .map_err(|e| native_error("create test window", e))?;
                    let mut fields = Vec::new();
                    for (i, y) in [25, 175, 325].into_iter().enumerate() {
                        let style = if i == 2 {
                            ES_PASSWORD as u32
                        } else {
                            ES_MULTILINE as u32 | ES_AUTOVSCROLL as u32 | ES_WANTRETURN as u32
                        };
                        let edit = CreateWindowExW(
                            WS_EX_CLIENTEDGE,
                            w!("EDIT"),
                            w!(""),
                            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(style),
                            20,
                            y,
                            750,
                            if i == 2 { 45 } else { 125 },
                            Some(top),
                            Some(HMENU((i + 1) as *mut _)),
                            Some(instance.into()),
                            None,
                        )
                        .map_err(|e| native_error("create test field", e))?;
                        let previous = SetWindowLongPtrW(
                            edit,
                            GWLP_WNDPROC,
                            editor_proc as *const () as isize,
                        );
                        SetWindowLongPtrW(edit, GWLP_USERDATA, previous);
                        fields.push(edit);
                    }
                    Ok((top, fields))
                }
            })();
            let (top, fields) = match result {
                Ok(v) => v,
                Err(e) => {
                    let _ = ready.send(Err(e));
                    return;
                }
            };
            OWNED_TEST_TOP.store(num(top), Ordering::Release);
            // Installed before the Herro child: a configured Herro hook is
            // newer and suppresses before this observer; removing its hook
            // restores pass-through here even if a different app remaps the
            // eventual WM_XBUTTON messages farther down the global hook chain.
            let observer = unsafe {
                SetWindowsHookExW(
                    WH_MOUSE_LL,
                    Some(mouse_observer),
                    GetModuleHandleW(None).ok().map(Into::into),
                    0,
                )
            };
            let observer = match observer {
                Ok(observer) => observer,
                Err(error) => {
                    let _ = ready.send(Err(format!("install test mouse observer: {error}")));
                    unsafe {
                        let _ = DestroyWindow(top);
                    }
                    return;
                }
            };
            let _ = ready.send(Ok((
                num(top),
                fields.iter().copied().map(num).collect::<Vec<_>>(),
            )));
            let mut running = true;
            while running {
                match rx.try_recv() {
                    Ok(WindowCommand::FocusParentPointer(i, reply)) => {
                        let result = (|| {
                            let field = *fields.get(i).ok_or("unknown test field")?;
                            unsafe {
                                let _ = ShowWindow(top, SW_RESTORE);
                                let _ = SetForegroundWindow(top);
                                let _ = SetFocus(Some(top));
                                ensure(
                                    GetForegroundWindow() == top,
                                    "could not foreground owned nearest-field fixture",
                                )?;
                                ensure(
                                    windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() == top,
                                    "could not focus noneditable owned top window",
                                )?;
                                let mut rect = RECT::default();
                                GetWindowRect(field, &mut rect).map_err(|e| e.to_string())?;
                                SetPhysicalCursorPos(rect.left + 40, rect.top + 25)
                                    .map_err(|e| e.to_string())?;
                                Ok([
                                    rect.left,
                                    rect.top,
                                    rect.right - rect.left,
                                    rect.bottom - rect.top,
                                ])
                            }
                        })();
                        let _ = reply.send(result);
                    }
                    Ok(WindowCommand::Focus(i, reply)) => {
                        let result = (|| -> Result<(), String> {
                            let field = *fields.get(i).ok_or("unknown test field")?;
                            // SAFETY: Both borrowed handles belong to this thread and process.
                            unsafe {
                                let _ = ShowWindow(top, SW_RESTORE);
                                let _ = SetForegroundWindow(top);
                                let _ = SetFocus(Some(field));
                                let mut rect = RECT::default();
                                GetWindowRect(field, &mut rect).map_err(|e| e.to_string())?;
                                SetPhysicalCursorPos(rect.left + 40, rect.top + 25)
                                    .map_err(|e| e.to_string())?;
                                if GetForegroundWindow() != top {
                                    return Err(
                                        "Could not focus owned test window; no input sent".into()
                                    );
                                }
                            }
                            Ok(())
                        })();
                        let _ = reply.send(result);
                    }
                    Ok(WindowCommand::Set(i, text, reply)) => {
                        let result = fields
                            .get(i)
                            .ok_or_else(|| "unknown test field".to_owned())
                            .and_then(|field| {
                                let value = wide(&text);
                                unsafe {
                                    SetWindowTextW(*field, PCWSTR(value.as_ptr()))
                                        .map_err(|e| e.to_string())?;
                                    SendMessageW(
                                        *field,
                                        0x00B1,
                                        Some(WPARAM(text.encode_utf16().count())),
                                        Some(LPARAM(text.encode_utf16().count() as isize)),
                                    );
                                }
                                Ok(())
                            });
                        let _ = reply.send(result);
                    }
                    Ok(WindowCommand::Read(i, reply)) => {
                        let result = fields
                            .get(i)
                            .map(|field| unsafe {
                                let length = GetWindowTextLengthW(*field).max(0) as usize;
                                let mut buffer = vec![0u16; length + 1];
                                let n = GetWindowTextW(*field, &mut buffer).max(0) as usize;
                                String::from_utf16_lossy(&buffer[..n])
                            })
                            .unwrap_or_default();
                        let _ = reply.send(result);
                    }
                    Ok(WindowCommand::Selection(i, reply)) => {
                        let (mut start, mut end) = (0u32, 0u32);
                        if let Some(field) = fields.get(i) {
                            unsafe {
                                SendMessageW(
                                    *field,
                                    0x00B0,
                                    Some(WPARAM((&mut start as *mut u32) as usize)),
                                    Some(LPARAM((&mut end as *mut u32) as isize)),
                                );
                            }
                        }
                        let _ = reply.send((start, end));
                    }
                    Ok(WindowCommand::Close) | Err(mpsc::TryRecvError::Disconnected) => {
                        running = false
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                }
                // SAFETY: This is the owner thread's standard nonblocking message pump.
                unsafe {
                    let mut message = MSG::default();
                    while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                        if message.message == WM_QUIT {
                            running = false;
                            break;
                        }
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                    // Wake immediately for cross-process UIA/COM requests.
                    // Blocking on the Rust command channel first delayed every
                    // provider property by the scheduler timer quantum.
                    let _ = MsgWaitForMultipleObjectsEx(None, 8, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            }
            OWNED_TEST_TOP.store(0, Ordering::Release);
            unsafe {
                let _ = UnhookWindowsHookEx(observer);
                let _ = DestroyWindow(top);
            }
        });
        let (top, _fields) = wait
            .recv_timeout(Duration::from_secs(5))
            .map_err(|e| e.to_string())??;
        Ok(Self {
            top,
            tx,
            thread: Some(handle),
        })
    }
    fn focus(&self, index: usize) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(WindowCommand::Focus(index, tx))
            .map_err(|e| e.to_string())?;
        rx.recv_timeout(Duration::from_secs(2))
            .map_err(|e| e.to_string())??;
        pump_wait(Duration::from_millis(80));
        self.guard()
    }
    fn focus_parent_pointer(&self, index: usize) -> Result<[i32; 4], String> {
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(WindowCommand::FocusParentPointer(index, tx))
            .map_err(|e| e.to_string())?;
        let rect = rx
            .recv_timeout(Duration::from_secs(2))
            .map_err(|e| e.to_string())??;
        pump_wait(Duration::from_millis(100));
        self.guard()?;
        self.pointer_guard()?;
        Ok(rect)
    }
    fn set(&self, index: usize, text: &str) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(WindowCommand::Set(index, text.into(), tx))
            .map_err(|e| e.to_string())?;
        rx.recv_timeout(Duration::from_secs(2))
            .map_err(|e| e.to_string())?
    }
    fn read(&self, index: usize) -> Result<String, String> {
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(WindowCommand::Read(index, tx))
            .map_err(|e| e.to_string())?;
        rx.recv_timeout(Duration::from_secs(2))
            .map_err(|e| e.to_string())
    }
    fn selection(&self, index: usize) -> Result<(u32, u32), String> {
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(WindowCommand::Selection(index, tx))
            .map_err(|e| e.to_string())?;
        rx.recv_timeout(Duration::from_secs(2))
            .map_err(|e| e.to_string())
    }
    fn guard(&self) -> Result<(), String> {
        unsafe {
            let top = GetForegroundWindow();
            let mut pid = 0;
            GetWindowThreadProcessId(top, Some(&mut pid));
            if num(top) != self.top || pid != std::process::id() {
                return Err("Foreground left the owned test window; input test stopped".into());
            }
        }
        Ok(())
    }
    fn key(&self, vk: u16, up: bool) -> Result<(), String> {
        self.guard()?;
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    dwFlags: if up {
                        KEYEVENTF_KEYUP
                    } else {
                        Default::default()
                    },
                    ..Default::default()
                },
            },
        };
        let sent = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
        if sent != 1 {
            return Err(format!("test SendInput sent {sent}/1 events"));
        }
        Ok(())
    }
    fn press(&self, vk: u16, hold: Duration) -> Result<(), String> {
        self.key(vk, false)?;
        pump_wait(hold);
        self.key(vk, true)
    }
    fn mouse_forward(&self, up: bool) -> Result<(), String> {
        self.guard()?;
        self.pointer_guard()?;
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    mouseData: 2,
                    dwFlags: if up {
                        MOUSEEVENTF_XUP
                    } else {
                        MOUSEEVENTF_XDOWN
                    },
                    ..Default::default()
                },
            },
        };
        let sent = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
        ensure(sent == 1, "test MouseForward input could not be sent")
    }
    fn pointer_guard(&self) -> Result<(), String> {
        // Unlike keyboard input, side buttons route to the pointer's physical
        // window. Foreground ownership alone is not a sufficient mouse guard.
        unsafe {
            let mut point = windows::Win32::Foundation::POINT::default();
            GetPhysicalCursorPos(&mut point).map_err(|e| e.to_string())?;
            let under = WindowFromPhysicalPoint(point);
            if num(GetAncestor(under, GA_ROOT)) != self.top {
                return Err(format!(
                    "physical pointer not over owned fixture: point=[{},{}],root={},expected={}",
                    point.x,
                    point.y,
                    num(GetAncestor(under, GA_ROOT)),
                    self.top
                ));
            }
        }
        Ok(())
    }
}
impl Drop for Editors {
    fn drop(&mut self) {
        let _ = self.tx.send(WindowCommand::Close);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct OriginalClipboard {
    object: Option<IDataObject>,
    initialized: bool,
}
static QUALIFICATION_CLIPBOARD_TOKEN: OnceLock<Vec<u8>> = OnceLock::new();
static OWNED_CORE_PIDS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
impl OriginalClipboard {
    fn save() -> Result<Self, String> {
        unsafe {
            OleInitialize(None).map_err(|e| e.to_string())?;
            let object = match OleGetClipboard() {
                Ok(object) => Some(object),
                Err(error) => {
                    OleUninitialize();
                    return Err(format!(
                        "preserve original clipboard before testing: {error}"
                    ));
                }
            };
            let _ = QUALIFICATION_CLIPBOARD_TOKEN
                .set(format!("qualification:{}", std::process::id()).into_bytes());
            Ok(Self {
                object,
                initialized: true,
            })
        }
    }
}
impl Drop for OriginalClipboard {
    fn drop(&mut self) {
        if self.initialized {
            let owner_format = unsafe { RegisterClipboardFormatW(w!("HerroQualification.Owner")) };
            let native_format =
                unsafe { RegisterClipboardFormatW(w!("Herro.ClipboardTransaction")) };
            let owner = clipboard_bytes(HWND::default(), owner_format).ok();
            let native = clipboard_bytes(HWND::default(), native_format).ok();
            let tagged = owner.as_ref().is_some_and(|bytes| {
                QUALIFICATION_CLIPBOARD_TOKEN
                    .get()
                    .is_some_and(|token| bytes.starts_with(token))
            });
            let native_owned = native.as_ref().is_some_and(|bytes| {
                bytes.starts_with(format!("{}:", std::process::id()).as_bytes())
                    || OWNED_CORE_PIDS.lock().ok().is_some_and(|pids| {
                        pids.iter()
                            .any(|pid| bytes.starts_with(format!("{pid}:").as_bytes()))
                    })
            });
            unsafe {
                let object = self.object.take();
                if (tagged || native_owned)
                    && let Some(object) = &object
                {
                    let _ = OleSetClipboard(object);
                    let _ = OleFlushClipboard();
                }
                // Release the retained IDataObject while its original STA is
                // still initialized. A subsequent external user copy wins.
                drop(object);
                OleUninitialize();
            }
        }
    }
}
struct ClipboardLock;
impl ClipboardLock {
    fn open(owner: HWND) -> Result<Self, String> {
        let start = Instant::now();
        loop {
            if unsafe { OpenClipboard(Some(owner)) }.is_ok() {
                return Ok(Self);
            }
            if start.elapsed() > Duration::from_secs(2) {
                return Err("could not open clipboard for qualification".into());
            }
            pump_wait(Duration::from_millis(10));
        }
    }
}
impl Drop for ClipboardLock {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}
fn transfer(format: u32, bytes: &[u8]) -> Result<(), String> {
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| e.to_string())?;
        let pointer = GlobalLock(memory);
        if pointer.is_null() {
            return Err("clipboard GlobalLock failed".into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.cast::<u8>(), bytes.len());
        let _ = GlobalUnlock(memory);
        SetClipboardData(format, Some(HANDLE(memory.0))).map_err(|e| e.to_string())?;
    }
    Ok(())
}
fn set_clipboard(owner: HWND, text: &str, binary: Option<&[u8]>) -> Result<u32, String> {
    let _lock = ClipboardLock::open(owner)?;
    unsafe {
        EmptyClipboard().map_err(|e| e.to_string())?;
    }
    let owner = unsafe { RegisterClipboardFormatW(w!("HerroQualification.Owner")) };
    transfer(
        owner,
        QUALIFICATION_CLIPBOARD_TOKEN
            .get()
            .ok_or("clipboard preservation was not initialized")?,
    )?;
    let unicode: Vec<u8> = wide(text).iter().flat_map(|c| c.to_le_bytes()).collect();
    transfer(13, &unicode)?;
    let custom = unsafe { RegisterClipboardFormatW(w!("HerroQualification.Binary")) };
    if let Some(bytes) = binary {
        transfer(custom, bytes)?;
    }
    Ok(custom)
}
fn clipboard_bytes(owner: HWND, format: u32) -> Result<Vec<u8>, String> {
    let _lock = ClipboardLock::open(owner)?;
    unsafe {
        let value = GetClipboardData(format).map_err(|e| e.to_string())?;
        let memory = HGLOBAL(value.0);
        let length = GlobalSize(memory);
        let pointer = GlobalLock(memory);
        if pointer.is_null() {
            return Err("read clipboard GlobalLock failed".into());
        }
        let bytes = std::slice::from_raw_parts(pointer.cast::<u8>(), length).to_vec();
        let _ = GlobalUnlock(memory);
        Ok(bytes)
    }
}
fn clipboard_text(owner: HWND) -> Result<String, String> {
    let bytes = clipboard_bytes(owner, 13)?;
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|c| *c != 0)
        .collect();
    Ok(String::from_utf16_lossy(&units))
}

struct Rpc {
    child: Child,
    input: Arc<Mutex<ChildStdin>>,
    messages: mpsc::Receiver<Value>,
    backlog: VecDeque<Value>,
    next: u64,
    heartbeat: Arc<AtomicBool>,
}
impl Rpc {
    fn spawn(executable: &Path, project: &Path, profile: &Path) -> Result<Self, String> {
        let mut child = Command::new(executable)
            .args(["--rpc", "--qualification", "--profile"])
            .arg(profile)
            .arg("--project-root")
            .arg(project)
            .env("HERRO_FAKE_AUDIO", project.join("tools/sample.wav"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        if let Ok(mut pids) = OWNED_CORE_PIDS.lock() {
            pids.push(child.id());
        }
        let input = Arc::new(Mutex::new(child.stdin.take().ok_or("core stdin missing")?));
        let stdout = child.stdout.take().ok_or("core stdout missing")?;
        let stderr = child.stderr.take().ok_or("core stderr missing")?;
        let (tx, messages) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                match line {
                    Ok(line) => {
                        if let Ok(value) = serde_json::from_str(&line)
                            && tx.send(value).is_err()
                        {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                eprintln!("Core diagnostic: {line}");
            }
        });
        let heartbeat = Arc::new(AtomicBool::new(true));
        let alive = heartbeat.clone();
        let writer = input.clone();
        thread::spawn(move || {
            while alive.load(Ordering::Acquire) {
                if let Ok(mut input) = writer.lock() {
                    let _ = writeln!(
                        input,
                        "{}",
                        json!({"op":"app.heartbeat","args":{"visible":true}})
                    );
                    let _ = input.flush();
                }
                pump_wait(Duration::from_millis(300));
            }
        });
        Ok(Self {
            child,
            input,
            messages,
            backlog: VecDeque::new(),
            next: 0,
            heartbeat,
        })
    }
    fn write(&self, value: &Value) -> Result<(), String> {
        let mut input = self.input.lock().map_err(|_| "RPC input poisoned")?;
        writeln!(input, "{value}")
            .and_then(|_| input.flush())
            .map_err(|e| e.to_string())
    }
    fn next_message(&self, until: Instant) -> Result<Value, String> {
        loop {
            // The main thread is an OLE STA because it retains the original
            // clipboard object. Service its Windows/COM messages while waiting
            // for another process to inspect the owned test editor through UIA.
            unsafe {
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            if Instant::now() >= until {
                return Err("response deadline expired".into());
            }
            match self.messages.recv_timeout(Duration::from_millis(10)) {
                Ok(value) => return Ok(value),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(error) => return Err(error.to_string()),
            }
        }
    }
    fn request(&mut self, op: &str, args: Value) -> Result<Value, String> {
        self.next += 1;
        let id = self.next;
        self.write(&json!({"id":id,"op":op,"args":args}))?;
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let value = self
                .next_message(until)
                .map_err(|e| format!("RPC {op} response: {e}"))?;
            if value["id"].as_u64() == Some(id) {
                return if value["ok"].as_bool() == Some(true) {
                    Ok(value["result"].clone())
                } else {
                    Err(format!("RPC {op}: {}", value["error"]))
                };
            }
            self.backlog.push_back(value);
            if self.backlog.len() > 2048 {
                self.backlog.pop_front();
            }
        }
    }
    fn event(
        &mut self,
        name: &str,
        timeout: Duration,
        accept: impl Fn(&Value) -> bool,
    ) -> Result<Value, String> {
        let until = Instant::now() + timeout;
        loop {
            if let Some(index) = self
                .backlog
                .iter()
                .position(|v| v["event"] == name && accept(&v["data"]))
            {
                return Ok(self.backlog.remove(index).unwrap()["data"].clone());
            }
            let value = self.next_message(until).map_err(|e| {
                format!(
                    "wait for {name}: {e}; last events {}",
                    serde_json::to_string(&self.backlog).unwrap_or_default()
                )
            })?;
            self.backlog.push_back(value);
            if self.backlog.len() > 2048 {
                self.backlog.pop_front();
            }
        }
    }
    fn clear_events(&mut self) {
        self.backlog.clear();
        while self.messages.try_recv().is_ok() {}
    }
}
impl Drop for Rpc {
    fn drop(&mut self) {
        let _ = self.write(&json!({"id":999999,"op":"app.quit","args":{}}));
        self.heartbeat.store(false, Ordering::Release);
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if self.child.try_wait().ok().flatten().is_some() {
                return;
            }
            if Instant::now() > until {
                let _ = self.child.kill();
                let _ = self.child.wait();
                return;
            }
            pump_wait(Duration::from_millis(20));
        }
    }
}

fn check(report: &mut Vec<Value>, name: &str, result: Result<Value, String>) -> bool {
    match result {
        Ok(detail) => {
            eprintln!("Qualification check {name}: passed");
            report.push(json!({"name":name,"passed":true,"detail":detail}));
            true
        }
        Err(error) => {
            eprintln!("Qualification check {name}: FAILED: {error}");
            report.push(json!({"name":name,"passed":false,"error":error}));
            false
        }
    }
}
fn ensure(condition: bool, message: &str) -> Result<(), String> {
    if condition {
        Ok(())
    } else {
        Err(message.into())
    }
}
fn target_call(target: &Targeter, method: &str, args: Value) -> Result<Value, String> {
    let target = target.clone();
    let method = method.to_owned();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(target.dispatch(&method, &args));
    });
    let until = Instant::now() + Duration::from_secs(4);
    loop {
        match rx.try_recv() {
            Ok(value) => return value,
            Err(mpsc::TryRecvError::Disconnected) => return Err("target call disconnected".into()),
            Err(mpsc::TryRecvError::Empty) => {}
        }
        if Instant::now() >= until {
            return Err("target call qualification deadline expired".into());
        }
        pump_wait(Duration::from_millis(5));
    }
}
fn python_resolution_probe(editors: &Editors, x: i32, y: i32) -> Result<Value, String> {
    editors.guard()?;
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let oracle = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .ok_or("USERPROFILE unavailable")?
        .join("Documents/Codex/2026-11-02/herro-rust-rewrite/before");
    let isolated =
        std::env::temp_dir().join(format!("herro-uia-python-probe-{}", std::process::id()));
    fs::create_dir_all(&isolated).map_err(|e| e.to_string())?;
    let code = "import ctypes,json,sys,dataclasses,time\nctypes.windll.user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))\nctypes.windll.user32.GetForegroundWindow.restype=ctypes.c_void_p\nsys.path.insert(0,sys.argv[1])\nfrom herro.target import Targeter\nif ctypes.windll.user32.GetForegroundWindow()!=int(sys.argv[4]): raise RuntimeError('owned window lost focus')\nstarted=time.perf_counter()\nowner=Targeter()\ncreated=time.perf_counter()\ntarget=owner.resolve(int(sys.argv[2]),int(sys.argv[3])).result(timeout=12)\nfinished=time.perf_counter()\nvalue=dataclasses.asdict(target) if target else None\nif value: value[\'qualification_timing\']={\'total_seconds\':finished-started,\'resolve_seconds\':finished-created}\nif value and value['hwnd']!=int(sys.argv[4]): raise RuntimeError('probe resolved outside owned window')\nprint(json.dumps(value))\n";
    let mut child = Command::new(project.join(".venv/Scripts/python.exe"))
        .args(["-B", "-c", code])
        .arg(oracle)
        .arg(x.to_string())
        .arg(y.to_string())
        .arg(editors.top.to_string())
        .env("APPDATA", &isolated)
        .env("HERRO_PROFILE", isolated.join("Herro"))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x08000000)
        .spawn()
        .map_err(|e| e.to_string())?;
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            if !status.success() {
                return Err(format!("original Python resolution probe exited {status}"));
            }
            let mut text = String::new();
            child
                .stdout
                .take()
                .ok_or("probe stdout absent")?
                .read_to_string(&mut text)
                .map_err(|e| e.to_string())?;
            return serde_json::from_str(&text)
                .map_err(|e| format!("parse original Python probe: {e}"));
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            return Err("original Python resolve exceeded15s".into());
        }
        pump_wait(Duration::from_millis(5));
    }
}
fn mouse_baseline(editors: &Editors, checks: &mut Vec<Value>) -> Result<(), String> {
    editors.focus(0)?;
    check(
        checks,
        "native_unbound_side_button_baseline",
        (|| {
            let before = OBSERVED_XBUTTON_EVENTS.load(Ordering::Relaxed);
            editors.mouse_forward(false)?;
            pump_wait(Duration::from_millis(50));
            editors.mouse_forward(true)?;
            pump_wait(Duration::from_millis(100));
            let delta = OBSERVED_XBUTTON_EVENTS.load(Ordering::Relaxed) - before;
            ensure(
                delta >= 2,
                "native side-button baseline did not reach pass-through test observer",
            )?;
            Ok(
                json!({"native_hook_events_without_herro":delta,"window_messages":DELIVERED_XBUTTON_EVENTS.load(Ordering::Relaxed)}),
            )
        })(),
    );
    Ok(())
}
fn direct_checks(
    editors: &Editors,
    checks: &mut Vec<Value>,
    mut rpc: Option<&mut Rpc>,
) -> Result<(), String> {
    let clipboard = ClipboardService::new()?;
    let target = Targeter::new()?;
    check(
        checks,
        "physical_pointer_nearest_editable_field",
        (|| {
            let expected = editors.focus_parent_pointer(1)?;
            let (x, y) = herro_desktop::windows::target::cursor_pos()?;
            let began = Instant::now();
            let cold = if let Some(core) = rpc.as_mut() {
                core.request("windows.resolve", json!({"x":x,"y":y}))
            } else {
                target_call(&target, "resolve", json!({"x":x,"y":y}))
            };
            let elapsed = began.elapsed().as_secs_f64();
            let resolved = match cold {
                Ok(value) => value,
                Err(cold_error) => {
                    editors.focus(0)?;
                    let warmup = target_call(&target, "writing_context", json!({}));
                    let expected_warm = editors.focus_parent_pointer(1)?;
                    let warm = target_call(&target, "resolve", json!({"x":x,"y":y}));
                    let baseline = python_resolution_probe(editors, x, y);
                    return Err(format!(
                        "cold resolve failed: {cold_error}; warmup={warmup:?}; warm expected={expected_warm:?}; warm result={warm:?}; original Python={baseline:?}"
                    ));
                }
            };
            ensure(
                resolved["hwnd"].as_u64() == Some(editors.top),
                "pointer resolved outside owned top window",
            )?;
            ensure(
                resolved["text_field"]["rect"] == json!(expected),
                "physical pointer did not resolve the second editable field",
            )?;
            let baseline = python_resolution_probe(editors, x, y)?;
            ensure(
                resolved["text_field"] == baseline["text_field"]
                    && resolved["hwnd"] == baseline["hwnd"]
                    && resolved["reason"] == baseline["reason"],
                "native nearest result differed from immutable Python baseline",
            )?;
            Ok(
                json!({"physical_point":[x,y],"expected_rect":expected,"resolved_rect":resolved["text_field"]["rect"],"original_python_rect":baseline["text_field"]["rect"],"original_python_reason":baseline["reason"],"original_python_elapsed":baseline["qualification_timing"],"native_resolve_seconds":elapsed,"process_boundary":if rpc.is_some(){"production core out of process"}else{"self UIA diagnostic"},"source_parity":true}),
            )
        })(),
    );
    editors.set(0, "we said")?;
    editors.focus(0)?;
    check(
        checks,
        "owned_editor_text_context_capability",
        (|| {
            let ctx = target_call(&target, "writing_context", json!({}))?;
            ensure(
                ctx["before"] == "we said" && ctx["selected"] == "",
                "owned EDIT provider did not expose its current caret text",
            )?;
            Ok(
                json!({"context":ctx,"before_matches":ctx["before"]=="we said","win32_selection":editors.selection(0)?}),
            )
        })(),
    );
    check(
        checks,
        "native_identity_and_protected_field",
        (|| {
            let identity = target.dispatch("identity", &json!({}))?;
            ensure(
                identity["hwnd"].as_u64() == Some(editors.top),
                "identity did not match test window",
            )?;
            editors.focus(2)?;
            let protected = target.dispatch("identity", &json!({}))?;
            ensure(
                protected["protected"] == true,
                "password test field not protected",
            )?;
            editors.focus(0)?;
            Ok(json!({"owned_window":true,"protected_field_excluded":true}))
        })(),
    );
    editors.set(0, "")?;
    editors.focus(0)?;
    check(
        checks,
        "clipboard_unicode_and_nontext_restoration",
        (|| {
            let format = set_clipboard(
                hwnd(editors.top),
                "original clipboard α 😀",
                Some(&[0, 1, 2, 255, 17]),
            )?;
            clipboard.paste_guarded("qualification Unicode α 😀", true, false, editors.top)?;
            pump_wait(Duration::from_millis(150));
            ensure(
                editors.read(0)? == "qualification Unicode α 😀",
                "Unicode paste differs",
            )?;
            pump_wait(Duration::from_millis(600));
            ensure(
                clipboard_text(hwnd(editors.top))? == "original clipboard α 😀",
                "original Unicode clipboard not restored",
            )?;
            ensure(
                clipboard_bytes(hwnd(editors.top), format)?.starts_with(&[0, 1, 2, 255, 17]),
                "nontext clipboard format not restored",
            )?;
            Ok(json!({"unicode_exact":true,"nontext_exact":true}))
        })(),
    );
    editors.set(0, "")?;
    editors.focus(0)?;
    check(
        checks,
        "identical_later_copy_is_not_clobbered",
        (|| {
            set_clipboard(hwnd(editors.top), "old original", None)?;
            clipboard.paste_guarded("identical later copy", true, false, editors.top)?;
            set_clipboard(hwnd(editors.top), "identical later copy", None)?;
            pump_wait(Duration::from_millis(700));
            ensure(
                clipboard_text(hwnd(editors.top))? == "identical later copy",
                "later identical copy was overwritten",
            )?;
            Ok(json!({"later_copy_retained":true}))
        })(),
    );
    editors.set(0, "unchanged")?;
    editors.focus(0)?;
    check(
        checks,
        "wrong_window_guard_refuses_input",
        (|| {
            let result = clipboard.paste_guarded("must not appear", true, false, editors.top + 1);
            ensure(result.is_err(), "wrong-window paste unexpectedly accepted")?;
            ensure(
                editors.read(0)? == "unchanged",
                "wrong-window paste modified field",
            )?;
            Ok(json!({"input_refused":true}))
        })(),
    );
    clipboard.restore_now()?;
    Ok(())
}

fn runtime_checks(editors: &Editors, rpc: &mut Rpc, checks: &mut Vec<Value>) -> Result<(), String> {
    let ready = rpc.event("engine", Duration::from_secs(100), |v| {
        v.as_str().is_some_and(|s| s.starts_with("Ready"))
    })?;
    check(
        checks,
        "real_bark_worker_ready",
        Ok(json!({"backend":ready})),
    );
    editors.set(0, "")?;
    editors.set(1, "second field untouched")?;
    editors.focus(0)?;
    rpc.clear_events();
    let baseline = rpc.request("store.stats", json!({}))?["sessions"]
        .as_u64()
        .unwrap_or(0);
    check(
        checks,
        "native_f24_to_real_bark_to_guarded_paste",
        (|| {
            editors.press(0x87, Duration::from_millis(450))?;
            let input = rpc.event("input_sent", Duration::from_secs(20), |_| true)?;
            pump_wait(Duration::from_millis(250));
            let text = editors.read(0)?;
            ensure(
                !text.trim().is_empty(),
                "native full pipeline left test field empty",
            )?;
            ensure(
                editors.read(1)? == "second field untouched",
                "dictation touched second field",
            )?;
            let history = rpc.request("store.history", json!({"limit":1}))?;
            let item = history
                .as_array()
                .and_then(|a| a.first())
                .ok_or("dictation history missing")?;
            let expected =
                herro_core::context::fit(item["text"].as_str().unwrap_or(""), None, true, &[], &[]);
            ensure(
                text == expected,
                "inserted text differs from saved dictation plus field fitting",
            )?;
            let native_context = target_call(&Targeter::new()?, "writing_context", json!({}))?;
            ensure(
                rpc.request("store.stats", json!({}))?["sessions"].as_u64() == Some(baseline + 1),
                "history count did not increment once",
            )?;
            Ok(
                json!({"input":input,"text_characters":text.chars().count(),"history_added":1,"second_field_unchanged":true,"postpaste_native_context":native_context,"win32_selection":editors.selection(0)?}),
            )
        })(),
    );
    editors.focus(0)?;
    check(
        checks,
        "guarded_restore_original",
        (|| {
            pump_wait(Duration::from_millis(350));
            let before_diagnostics = rpc.request("app.diagnostics", json!({}))?;
            let before_context = rpc.request("windows.writing_context", json!({}))?;
            let history = rpc.request("store.history", json!({"limit":1}))?;
            let raw = history[0]["raw"]
                .as_str()
                .ok_or("raw history unavailable")?
                .to_owned();
            rpc.request("dictation.restore", json!({}))?;
            let until = Instant::now() + Duration::from_secs(3);
            while editors.read(0)?.trim() != raw.trim() && Instant::now() < until {
                pump_wait(Duration::from_millis(40));
            }
            rpc.request("ping", json!({}))?;
            let text = editors.read(0)?;
            if text.trim() != raw.trim() {
                let after_diagnostics = rpc.request("app.diagnostics", json!({}))?;
                let after_context = rpc.request("windows.writing_context", json!({}))?;
                let events: Vec<Value> = rpc
                    .backlog
                    .iter()
                    .filter(|v| v["event"] == "error" || v["event"] == "review")
                    .cloned()
                    .collect();
                return Err(format!(
                    "RestoreOriginal mismatch: expected={raw:?},actual={text:?}; before_diagnostics={before_diagnostics};before_context={before_context};after_diagnostics={after_diagnostics};after_context={after_context};relevant_events={events:?}"
                ));
            }
            Ok(json!({"restored_exact_raw_wording":true}))
        })(),
    );
    editors.set(0, "edited text must remain")?;
    editors.set(1, "other field must remain")?;
    editors.focus(1)?;
    rpc.clear_events();
    check(
        checks,
        "restore_changed_field_routes_to_review",
        (|| {
            rpc.request("dictation.restore", json!({}))?;
            rpc.event("review", Duration::from_secs(5), |v| {
                v["message"]
                    .as_str()
                    .is_some_and(|s| s.contains("destination changed"))
            })?;
            ensure(
                editors.read(0)? == "edited text must remain"
                    && editors.read(1)? == "other field must remain",
                "guarded restore overwrote changed field",
            )?;
            Ok(json!({"changed_fields_untouched":true,"original_retained_for_review":true}))
        })(),
    );
    editors.set(0, "")?;
    editors.set(1, "different field")?;
    editors.focus(0)?;
    rpc.clear_events();
    check(
        checks,
        "focus_change_after_stop_routes_to_review",
        (|| {
            rpc.request("dictation.start", json!({}))?;
            pump_wait(Duration::from_millis(350));
            rpc.request("dictation.stop", json!({}))?;
            editors.focus(1)?;
            let review = rpc.event("review", Duration::from_secs(20), |_| true)?;
            pump_wait(Duration::from_millis(150));
            ensure(
                editors.read(0)?.is_empty(),
                "old field unexpectedly received late text",
            )?;
            ensure(
                editors.read(1)? == "different field",
                "new field received stale text",
            )?;
            Ok(json!({"review_message":review["message"],"both_fields_preserved":true}))
        })(),
    );
    editors.set(0, "")?;
    editors.focus(0)?;
    rpc.clear_events();
    check(
        checks,
        "cancelled_capture_has_no_history_or_paste",
        (|| {
            let count = rpc.request("store.stats", json!({}))?["sessions"].as_u64();
            rpc.request("dictation.start", json!({}))?;
            pump_wait(Duration::from_millis(300));
            rpc.request("dictation.cancel", json!({}))?;
            pump_wait(Duration::from_millis(700));
            ensure(
                editors.read(0)?.is_empty(),
                "cancelled capture inserted text",
            )?;
            ensure(
                rpc.request("store.stats", json!({}))?["sessions"].as_u64() == count,
                "cancelled capture added history",
            )?;
            Ok(json!({"cancelled_without_paste_or_history":true}))
        })(),
    );
    editors.set(0, "")?;
    editors.focus(0)?;
    rpc.clear_events();
    check(
        checks,
        "cancel_after_recognition_revokes_pending_input",
        (|| {
            rpc.request("dictation.start", json!({}))?;
            pump_wait(Duration::from_millis(350));
            rpc.request("dictation.stop", json!({}))?;
            rpc.event("working", Duration::from_secs(20), |value| value == false)?;
            rpc.request("dictation.cancel", json!({}))?;
            pump_wait(Duration::from_millis(1200));
            ensure(
                editors.read(0)?.is_empty(),
                "cancel after recognition allowed pending validation/input to paste",
            )?;
            let diagnostics = rpc.request("app.diagnostics", json!({}))?;
            ensure(
                diagnostics["pending_deliveries"].as_u64() == Some(0),
                "cancel left queued delivery",
            )?;
            Ok(json!({"late_insertion_permission_revoked":true,"field_unchanged":true}))
        })(),
    );
    editors.set(0, "we said")?;
    editors.focus(0)?;
    rpc.clear_events();
    check(
        checks,
        "live_mid_sentence_context_fitting",
        (|| {
            rpc.request("dictation.start", json!({}))?;
            pump_wait(Duration::from_millis(350));
            rpc.request("dictation.stop", json!({}))?;
            rpc.event("input_sent", Duration::from_secs(20), |_| true)?;
            pump_wait(Duration::from_millis(150));
            let history = rpc.request("store.history", json!({"limit":1}))?;
            let source = history[0]["text"].as_str().ok_or("history text missing")?;
            let expected = herro_core::context::fit(
                source,
                Some(&json!({"before":"we said","after":"","selected":""})),
                true,
                &[],
                &["hey".into()],
            );
            let actual = editors.read(0)?;
            if actual != format!("we said{expected}") {
                let context = rpc.request("windows.writing_context", json!({}))?;
                return Err(format!(
                    "live context fitting mismatch expected={:?},actual={actual:?},context={context}",
                    format!("we said{expected}")
                ));
            }
            Ok(json!({"mid_sentence_capitalization_and_spacing":true}))
        })(),
    );
    editors.set(0, "")?;
    editors.focus(0)?;
    rpc.clear_events();
    check(
        checks,
        "native_escape_cancels_without_history",
        (|| {
            let count = rpc.request("store.stats", json!({}))?["sessions"].as_u64();
            editors.key(0x87, false)?;
            pump_wait(Duration::from_millis(300));
            editors.press(0x1B, Duration::from_millis(30))?;
            editors.key(0x87, true)?;
            pump_wait(Duration::from_millis(700));
            ensure(
                editors.read(0)?.is_empty(),
                "Escape-cancelled capture inserted text",
            )?;
            ensure(
                rpc.request("store.stats", json!({}))?["sessions"].as_u64() == count,
                "Escape-cancelled capture added history",
            )?;
            Ok(json!({"native_escape_cancel":true}))
        })(),
    );
    editors.focus(0)?;
    rpc.clear_events();
    check(
        checks,
        "native_ordinary_chord_cancels_dictation",
        (|| {
            let count = rpc.request("store.stats", json!({}))?["sessions"].as_u64();
            editors.key(0x87, false)?;
            pump_wait(Duration::from_millis(180));
            editors.key(0xA2, false)?;
            pump_wait(Duration::from_millis(30));
            editors.key(0xA2, true)?;
            editors.key(0x87, true)?;
            pump_wait(Duration::from_millis(600));
            ensure(
                editors.read(0)?.is_empty(),
                "ordinary chord inserted dictation",
            )?;
            ensure(
                rpc.request("store.stats", json!({}))?["sessions"].as_u64() == count,
                "ordinary chord added history",
            )?;
            Ok(json!({"normal_modifier_chord_not_dictated":true}))
        })(),
    );
    editors.set(0, "")?;
    editors.focus(0)?;
    rpc.clear_events();
    check(
        checks,
        "native_double_tap_hands_free",
        (|| {
            let arguments: Vec<String> = std::env::args().collect();
            let repetitions = arguments
                .windows(2)
                .find(|pair| pair[0] == "--handsfree-repeats")
                .map(|pair| pair[1].parse::<usize>())
                .transpose()
                .map_err(|e| e.to_string())?
                .unwrap_or(3)
                .clamp(1, 10);
            for repetition in 0..repetitions {
                editors.set(0, "")?;
                editors.focus(0)?;
                rpc.clear_events();
                editors.press(0x87, Duration::from_millis(70))?;
                pump_wait(Duration::from_millis(100));
                editors.press(0x87, Duration::from_millis(70))?;
                rpc.event("recording", Duration::from_secs(5), |v| {
                    v["active"] == true && v["locked"] == true
                })?;
                pump_wait(Duration::from_millis(400));
                editors.press(0x87, Duration::from_millis(50))?;
                rpc.event("input_sent", Duration::from_secs(20), |_| true)?;
                pump_wait(Duration::from_millis(150));
                ensure(
                    !editors.read(0)?.trim().is_empty(),
                    "hands-free capture did not insert final transcript",
                )?;
                eprintln!(
                    "Hands-free repetition {}/{repetitions}: passed",
                    repetition + 1
                );
                pump_wait(Duration::from_millis(250));
            }
            Ok(json!({"locked_then_tap_to_finish":true,"successful_repetitions":repetitions}))
        })(),
    );
    editors.set(0, "")?;
    editors.focus(0)?;
    rpc.clear_events();
    check(
        checks,
        "native_mouse_forward_binding_and_suppression",
        (|| {
            rpc.request("settings.update", json!({"changes":{"hotkey":"6"}}))?;
            pump_wait(Duration::from_millis(180));
            let before = OBSERVED_XBUTTON_EVENTS.load(Ordering::Relaxed);
            editors.mouse_forward(false)?;
            pump_wait(Duration::from_millis(450));
            editors.mouse_forward(true)?;
            rpc.event("input_sent", Duration::from_secs(20), |_| true)?;
            pump_wait(Duration::from_millis(150));
            ensure(
                !editors.read(0)?.trim().is_empty(),
                "MouseForward did not dictate",
            )?;
            ensure(
                OBSERVED_XBUTTON_EVENTS.load(Ordering::Relaxed) == before,
                "configured side-button action leaked to owned editor",
            )?;
            rpc.request("settings.update", json!({"changes":{"hotkey":"135"}}))?;
            pump_wait(Duration::from_millis(200));
            let before_unbound = OBSERVED_XBUTTON_EVENTS.load(Ordering::Relaxed);
            editors.mouse_forward(false)?;
            pump_wait(Duration::from_millis(50));
            editors.mouse_forward(true)?;
            pump_wait(Duration::from_millis(100));
            ensure(
                OBSERVED_XBUTTON_EVENTS.load(Ordering::Relaxed) >= before_unbound + 2,
                "side button stayed suppressed after assigning a keyboard shortcut",
            )?;
            Ok(
                json!({"side_button_dictation":true,"ordinary_button_messages_suppressed":true,"ordinary_button_messages_restored_when_unbound":true}),
            )
        })(),
    );
    rpc.clear_events();
    check(
        checks,
        "learning_visible_countdown_scope_deny_and_pause",
        (|| {
            rpc.request(
                "settings.update",
                json!({"changes":{"learn_corrections":true,"learning_countdown":5}}),
            )?;
            rpc.request(
                "learning.propose",
                json!({"old":"Ruber","new":"Rupert","scope":"qa.learning"}),
            )?;
            let offer = rpc.event("correction", Duration::from_secs(3), |_| true)?;
            let id = offer["id"].clone();
            for _ in 0..15 {
                rpc.write(&json!({"op":"learning.heartbeat","args":{"id":id,"visible":false}}))?;
                pump_wait(Duration::from_millis(100));
            }
            eprintln!("Learning qualification: querying after hidden heartbeats");
            let terms = rpc.request("store.learned_terms", json!({}))?;
            ensure(
                !terms
                    .as_array()
                    .unwrap_or(&vec![])
                    .iter()
                    .any(|row| row[1] == "qa.learning"),
                "hidden countdown accepted a correction",
            )?;
            for _ in 0..56 {
                rpc.write(&json!({"op":"learning.heartbeat","args":{"id":id,"visible":true}}))?;
                pump_wait(Duration::from_millis(100));
            }
            eprintln!("Learning qualification: querying after visible heartbeats");
            let terms = rpc.request("store.learned_terms", json!({}))?;
            ensure(
                terms.as_array().is_some_and(|rows| {
                    rows.iter().any(|row| {
                        row[1] == "qa.learning" && row[2] == "Rupert" && row[3] == "Ruber"
                    })
                }),
                "visible expiry did not save scoped term",
            )?;
            let same = rpc.request("store.dictionary_for", json!({"scope":"qa.learning"}))?;
            let other = rpc.request("store.dictionary_for", json!({"scope":"qa.other"}))?;
            ensure(
                same.as_array()
                    .is_some_and(|rows| rows.iter().any(|row| row["word"] == "Rupert")),
                "scoped learned term missing in same app",
            )?;
            ensure(
                other
                    .as_array()
                    .is_some_and(|rows| !rows.iter().any(|row| row["word"] == "Rupert")),
                "scoped learned term leaked into another app",
            )?;
            rpc.clear_events();
            rpc.request(
                "learning.propose",
                json!({"old":"cloud code","new":"Claude Code","scope":"qa.deny"}),
            )?;
            let deny = rpc.event("correction", Duration::from_secs(3), |v| {
                v["scope"] == "qa.deny"
            })?;
            rpc.request("learning.deny", json!({"id":deny["id"]}))?;
            ensure(
                rpc.request(
                    "store.correction_allowed",
                    json!({"scope":"qa.deny","old":"cloud code","new":"Claude Code"}),
                )? == false,
                "denial did not suppress pair",
            )?;
            rpc.clear_events();
            rpc.request(
                "learning.propose",
                json!({"old":"herrow","new":"Herro","scope":"qa.pause"}),
            )?;
            rpc.event("correction", Duration::from_secs(3), |v| {
                v["scope"] == "qa.pause"
            })?;
            rpc.request("app.pause", json!({"paused":true}))?;
            rpc.request("app.pause", json!({"paused":false}))?;
            ensure(
                rpc.request(
                    "store.correction_allowed",
                    json!({"scope":"qa.pause","old":"herrow","new":"Herro"}),
                )? == true,
                "pause incorrectly learned or denied pending pair",
            )?;
            rpc.request(
                "settings.update",
                json!({"changes":{"learn_corrections":false}}),
            )?;
            Ok(
                json!({"hidden_time_preserved":true,"visible_autoaccept":true,"scope_retained":true,"deny_suppressed_pair":true,"pause_cancelled_without_denial":true}),
            )
        })(),
    );
    editors.focus(0)?;
    rpc.clear_events();
    check(
        checks,
        "verbatim_and_dictionary_snippet_pipeline",
        (|| {
            rpc.request(
                "store.upsert_word",
                json!({"word":"QualificationTerm","sounds_like":"thank you"}),
            )?;
            rpc.request(
                "store.save_snippet",
                json!({"trigger":"QualificationTerm","text":"Exact first line\nExact second line"}),
            )?;
            let settings = rpc.request("settings.get", json!({}))?;
            let entries = rpc.request("store.dictionary", json!({}))?;
            let snippets = rpc.request("store.snippets", json!({}))?;
            let processed=rpc.request("text.process",json!({"raw":"Thank you.","settings":settings,"entries":entries,"snippets":snippets,"context":{},"speech":1.0}))?;
            ensure(
                processed["text"]
                    .as_str()
                    .is_some_and(|s| s.contains("Exact first line\nExact second line")),
                "dictionary/snippet exact expansion failed",
            )?;
            rpc.request(
                "settings.update",
                json!({"changes":{"writing_style":"verbatim"}}),
            )?;
            let settings = rpc.request("settings.get", json!({}))?;
            let preserved=rpc.request("text.process",json!({"raw":"um thank you.","settings":settings,"entries":entries,"snippets":snippets,"context":{},"speech":1.0}))?;
            ensure(
                preserved["text"] == "um thank you.",
                "Verbatim modified recognized wording",
            )?;
            rpc.request(
                "settings.update",
                json!({"changes":{"writing_style":"natural"}}),
            )?;
            Ok(json!({"multiline_exact":true,"verbatim_exact":true}))
        })(),
    );
    Ok(())
}

fn microphone_check(checks: &mut Vec<Value>) {
    check(
        checks,
        "native_microphone_open_capture_discard",
        (|| {
            let devices = audio::input_devices()?;
            let mut recorder = audio::Recorder::new();
            recorder.set_warm_seconds(0.0);
            let start = Instant::now();
            recorder.start("")?;
            pump_wait(Duration::from_millis(400));
            let (samples, sr) = recorder.stop()?;
            recorder.close();
            ensure(sr == 16000, "native microphone output was not16kHz")?;
            ensure(!samples.is_empty(), "native microphone produced no frames")?;
            let seconds = samples.len() as f64 / f64::from(sr);
            drop(samples);
            Ok(
                json!({"devices":devices.len(),"sample_rate":sr,"captured_seconds":seconds,"elapsed_seconds":start.elapsed().as_secs_f64(),"saved":false,"transcribed":false}),
            )
        })(),
    );
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.iter().any(|a| a == "--unattended") {
        return Err("Requires --unattended and an explicitly available desktop; tests focus only owned windows".into());
    }
    let value = |key: &str| {
        args.iter()
            .position(|a| a == key)
            .and_then(|i| args.get(i + 1))
            .map(PathBuf::from)
    };
    let project = value("--project-root").unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap()
    });
    let executable =
        value("--executable").unwrap_or_else(|| project.join("target/debug/herro.exe"));
    let output = value("--output").unwrap_or_else(|| project.join("native-qualification.json"));
    let executable_hash = if args.iter().any(|a| a == "--skip-runtime") {
        None
    } else {
        Some(file_hash(&executable)?)
    };
    let hook_path = executable.with_file_name("herro-hook.exe");
    let hook_hash = if hook_path.is_file() {
        Some(file_hash(&hook_path)?)
    } else {
        None
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis();
    let profile = std::env::temp_dir().join(format!(
        "herro-native-qualification-{}-{now}",
        std::process::id()
    ));
    fs::create_dir_all(&profile).map_err(|e| e.to_string())?;
    let mut configuration = settings::defaults();
    for (key, value) in [
        ("hotkey", json!("135")),
        ("device", json!("cpu")),
        ("sounds", json!(false)),
        ("mute_audio", json!(false)),
        ("keep_mic_warm", json!(false)),
        ("richer_context", json!(false)),
        ("learn_corrections", json!(false)),
    ] {
        configuration[key] = value;
    }
    fs::write(
        profile.join("settings.json"),
        serde_json::to_vec_pretty(&configuration).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    let start = Instant::now();
    let _original = OriginalClipboard::save()?;
    let editors = Editors::new()?;
    let mut checks = Vec::new();
    let result = (|| {
        mouse_baseline(&editors, &mut checks)?;
        let mut rpc = if args.iter().any(|a| a == "--skip-runtime") {
            None
        } else {
            Some(Rpc::spawn(&executable, &project, &profile)?)
        };
        direct_checks(&editors, &mut checks, rpc.as_mut())?;
        if !args.iter().any(|a| a == "--target-rpc-only")
            && let Some(core) = rpc.as_mut()
        {
            runtime_checks(&editors, core, &mut checks)?;
        }
        drop(rpc);
        if args.iter().any(|a| a == "--microphone") {
            microphone_check(&mut checks);
        }
        Ok::<(), String>(())
    })();
    if let Err(error) = &result {
        checks.push(json!({"name":"qualification_runner","passed":false,"error":error}));
    }
    let passed = checks.iter().filter(|c| c["passed"] == true).count();
    let failed = checks.len() - passed;
    let receipt = json!({"ok":failed==0&&result.is_ok(),"profile":profile,"executable":executable,"rust_executable_sha256":executable_hash,"hook_executable_sha256":hook_hash,"checks":checks,"passed":passed,"failed":failed,"elapsed_seconds":start.elapsed().as_secs_f64(),"scope":"Owned temporary Windows editor fields and isolated Herro profile; no production data", "pending":["multi-monitor hardware variations","elevated-app UIPI acceptance","real user voice accuracy corpus","owned silent-session live muting tested separately in mute-live-qualification.json; all-app and hardware mute behavior not claimed"]});
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(&output, serde_json::to_vec_pretty(&receipt).unwrap()).map_err(|e| e.to_string())?;
    println!("{receipt}");
    result?;
    if failed > 0 {
        return Err(format!(
            "{failed} qualification checks failed; receipt {}",
            output.display()
        ));
    }
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("Herro native qualification: {error}");
        std::process::exit(1);
    }
}
