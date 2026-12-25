//! Native field targeting. All UI Automation interfaces live on one MTA thread.
//!
//! The public boundary contains owned JSON snapshots only. A timed-out caller
//! revokes its job before any later focus/click/selection operation can run.

use super::spell::SpellChecker;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, SyncSender},
};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Ole::{
    SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, keybd_event,
    mouse_event,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Interface, PWSTR};

const SHELL_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "Windows.UI.Core.CoreWindow",
    "XamlExplorerHostIslandWindow",
    "TopLevelWindowForOverflowXamlIsland",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub rect: [i32; 4],
}

impl Field {
    fn center(&self) -> (i32, i32) {
        let [x, y, w, h] = self.rect;
        (
            (x as f64 + w as f64 / 2.0) as i32,
            (y as f64 + h as f64 / 2.0) as i32,
        )
    }
}

pub fn distance(rect: [i32; 4], x: i32, y: i32) -> f64 {
    let [left, top, width, height] = rect.map(i64::from);
    let (x, y) = (i64::from(x), i64::from(y));
    let dx = (left - x).max(0).max(x - left - width) as f64;
    let dy = (top - y).max(0).max(y - top - height) as f64;
    dx.hypot(dy)
}

pub fn nearest(fields: &[Field], x: i32, y: i32) -> Option<Field> {
    fields
        .iter()
        .min_by(|a, b| {
            distance(a.rect, x, y)
                .total_cmp(&distance(b.rect, x, y))
                .then_with(|| {
                    (i64::from(a.rect[2]) * i64::from(a.rect[3]))
                        .cmp(&(i64::from(b.rect[2]) * i64::from(b.rect[3])))
                })
        })
        .cloned()
}

pub fn is_editable(
    kind: i32,
    focusable: bool,
    has_value: bool,
    read_only: bool,
    has_text: bool,
    framework: &str,
    rect: [i32; 4],
) -> bool {
    if !focusable || rect[2] < 4 || rect[3] < 4 {
        return false;
    }
    if kind == 50003 {
        return (has_value || has_text) && !read_only;
    }
    if kind != 50004 && kind != 50030 {
        return has_text && has_value && !read_only;
    }
    if has_value {
        return !read_only;
    }
    kind == 50004 || (has_text && framework != "Chrome" && framework != "Gecko")
}

fn hwnd_value(hwnd: HWND) -> u64 {
    hwnd.0 as usize as u64
}
fn as_hwnd(value: &Value) -> HWND {
    HWND(value.as_u64().unwrap_or(0) as usize as *mut _)
}
fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}
fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}
fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub fn cursor_pos() -> Result<(i32, i32), String> {
    let mut point = POINT::default();
    // SAFETY: UI Automation rectangles use physical pixels. This writes only
    // to the initialized stack buffer, independently of DPI virtualization.
    unsafe { GetPhysicalCursorPos(&mut point) }
        .map_err(|e| format!("read physical cursor position: {e}"))?;
    Ok((point.x, point.y))
}

pub fn foreground_app() -> String {
    // SAFETY: this function only queries an HWND; no borrowed handle is closed.
    process_name(unsafe { GetForegroundWindow() })
}

pub fn process_name(hwnd: HWND) -> String {
    if hwnd.is_invalid() {
        return String::new();
    }
    // SAFETY: process handle is owned here, initialized buffers are valid until
    // QueryFullProcessImageNameW returns, and CloseHandle runs on every success.
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buffer = [0u16; 4096];
        let mut length = buffer.len() as u32;
        let result = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        );
        let _ = CloseHandle(handle);
        if result.is_err() {
            return String::new();
        }
        let text = String::from_utf16_lossy(&buffer[..length as usize]);
        Path::new(&text)
            .file_stem()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

fn root_window_at(x: i32, y: i32) -> HWND {
    // SAFETY: borrowed window handles are used only for immediate native queries.
    unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) }
}

fn app_window(hwnd: HWND) -> bool {
    // SAFETY: all calls query borrowed HWNDs and initialized stack buffers.
    unsafe {
        if hwnd.is_invalid() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return false;
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4);
        let mut name = [0u16; 128];
        let length = GetClassNameW(hwnd, &mut name).max(0) as usize;
        cloaked == 0
            && !SHELL_CLASSES.contains(&String::from_utf16_lossy(&name[..length]).as_str())
            && GetWindowLongW(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW.0 as i32 == 0
            && GetWindowTextLengthW(hwnd) > 0
    }
}

fn top_window_on_monitor(monitor: HMONITOR) -> HWND {
    struct Search {
        monitor: HMONITOR,
        found: HWND,
    }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> BOOL {
        // SAFETY: EnumWindows calls synchronously and LPARAM points to Search.
        let search = unsafe { &mut *(param.0 as *mut Search) };
        if app_window(hwnd)
            && unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) } == search.monitor
        {
            search.found = hwnd;
            return false.into();
        }
        true.into()
    }
    let mut search = Search {
        monitor,
        found: HWND::default(),
    };
    // SAFETY: Search outlives the synchronous enumeration callback.
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM((&mut search as *mut Search) as isize));
    }
    search.found
}

struct Job {
    method: String,
    args: Value,
    response: SyncSender<Result<Value, String>>,
    cancelled: Arc<AtomicBool>,
    deadline: Instant,
}

fn run_if_live<T>(
    cancelled: &AtomicBool,
    deadline: Instant,
    operation: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    if cancelled.load(Ordering::Acquire) || Instant::now() >= deadline {
        Err("targeting request expired or cancelled".into())
    } else {
        operation()
    }
}

#[derive(Clone)]
pub struct Targeter {
    jobs: SyncSender<Job>,
}

impl Targeter {
    pub fn new() -> Result<Self, String> {
        let (jobs, incoming) = mpsc::sync_channel::<Job>(16);
        let (ready, wait) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("herro-targeting".into())
            .spawn(move || {
                // SAFETY: this owner thread is initialized once; interfaces are
                // constructed, used and destroyed before CoUninitialize below.
                let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok();
                if let Err(e) = initialized {
                    let _ = ready.send(Err(format!("initialize targeting COM: {e}")));
                    return;
                }
                match Worker::new() {
                    Ok(mut worker) => {
                        let _ = ready.send(Ok(()));
                        while let Ok(job) = incoming.recv() {
                            let result = run_if_live(&job.cancelled, job.deadline, || {
                                worker.dispatch(
                                    &job.method,
                                    &job.args,
                                    &job.cancelled,
                                    job.deadline,
                                )
                            });
                            let _ = job.response.send(result);
                        }
                        drop(worker);
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                    }
                }
                // SAFETY: no targeting COM objects remain in this apartment.
                unsafe {
                    CoUninitialize();
                }
            })
            .map_err(|e| format!("start targeting owner thread: {e}"))?;
        wait.recv_timeout(Duration::from_secs(5))
            .map_err(|e| format!("initialize UI Automation: {e}"))??;
        Ok(Self { jobs })
    }

    pub fn dispatch(&self, method: &str, args: &Value) -> Result<Value, String> {
        self.dispatch_with_cancel(method, args, Arc::new(AtomicBool::new(false)))
    }

    /// Share delivery's cancellation token with its queued native operations.
    /// Cancelling does not interrupt an in-progress COM call, but it revokes all
    /// subsequent focus, click and selection permission inside that operation.
    pub fn dispatch_with_cancel(
        &self,
        method: &str,
        args: &Value,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Value, String> {
        let timeout = Duration::from_millis(if method == "prepare" { 1500 } else { 2000 });
        if cancelled.load(Ordering::Acquire) {
            return Err("targeting request cancelled before enqueue".into());
        }
        let (reply, wait) = mpsc::sync_channel(1);
        self.jobs
            .try_send(Job {
                method: method.to_owned(),
                args: args.clone(),
                response: reply,
                cancelled: cancelled.clone(),
                deadline: Instant::now() + timeout,
            })
            .map_err(|e| format!("queue targeting request: {e}"))?;
        match wait.recv_timeout(timeout) {
            Ok(result) => result,
            Err(error) => {
                cancelled.store(true, Ordering::Release);
                Err(format!("targeting {method} timed out or stopped: {error}"))
            }
        }
    }
}

struct Worker {
    uia: IUIAutomation,
    condition: IUIAutomationCondition,
    cache: IUIAutomationCacheRequest,
    spell: Option<SpellChecker>,
}

impl Worker {
    fn new() -> Result<Self, String> {
        // SAFETY: caller owns this thread's initialized MTA. All interfaces stay
        // inside Worker and never enter a channel or other thread.
        unsafe {
            let uia2: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| format!("create UI Automation: {e}"))?;
            uia2.SetConnectionTimeout(1500).map_err(|e| e.to_string())?;
            uia2.SetTransactionTimeout(1500)
                .map_err(|e| e.to_string())?;
            let uia: IUIAutomation = uia2.cast().map_err(|e| e.to_string())?;
            let kinds = [50004, 50030, 50003]
                .iter()
                .map(|kind| {
                    uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(*kind))
                        .map(Some)
                })
                .collect::<windows::core::Result<Vec<_>>>()
                .map_err(|e| e.to_string())?;
            let kinds = uia
                .CreateOrConditionFromNativeArray(&kinds)
                .map_err(|e| e.to_string())?;
            let visible = uia
                .CreatePropertyCondition(UIA_IsOffscreenPropertyId, &VARIANT::from(false))
                .map_err(|e| e.to_string())?;
            let enabled = uia
                .CreatePropertyCondition(UIA_IsEnabledPropertyId, &VARIANT::from(true))
                .map_err(|e| e.to_string())?;
            let condition = uia
                .CreateAndConditionFromNativeArray(&[Some(kinds), Some(visible), Some(enabled)])
                .map_err(|e| e.to_string())?;
            let cache = uia.CreateCacheRequest().map_err(|e| e.to_string())?;
            for property in [
                UIA_ControlTypePropertyId,
                UIA_BoundingRectanglePropertyId,
                UIA_IsKeyboardFocusablePropertyId,
                UIA_IsValuePatternAvailablePropertyId,
                UIA_ValueIsReadOnlyPropertyId,
                UIA_IsTextPatternAvailablePropertyId,
                UIA_FrameworkIdPropertyId,
            ] {
                cache.AddProperty(property).map_err(|e| e.to_string())?;
            }
            Ok(Self {
                uia,
                condition,
                cache,
                spell: SpellChecker::new("en-US"),
            })
        }
    }

    fn dispatch(
        &mut self,
        method: &str,
        args: &Value,
        cancelled: &AtomicBool,
        deadline: Instant,
    ) -> Result<Value, String> {
        match method {
            "identity" => self.identity(),
            "target_matches" => self
                .target_matches(args.get("target").unwrap_or(args))
                .map(Value::Bool),
            "resolve" => self.resolve(
                args.get("x").and_then(Value::as_i64).unwrap_or(0) as i32,
                args.get("y").and_then(Value::as_i64).unwrap_or(0) as i32,
            ),
            "activate" => self
                .activate(args.get("target").unwrap_or(args), cancelled, deadline)
                .map(Value::String),
            "writing_context" => self.writing_context(args.get("target"), flag(args, "richer")),
            "correction_context" => self.correction_context(args.get("target")),
            "prepare" => {
                let text = string(args, "text");
                let keep = strings(&args["keep"]);
                let ctx = self.read_context(300, 80, 1000, false).ok().flatten();
                let candidate = text
                    .chars()
                    .take_while(char::is_ascii_alphabetic)
                    .collect::<String>()
                    .to_lowercase();
                let ordinary = if self.spell.as_mut().is_some_and(|s| s.is_word(&candidate)) {
                    vec![candidate]
                } else {
                    Vec::new()
                };
                Ok(Value::String(herro_core::context::fit(
                    text,
                    ctx.as_ref(),
                    args.get("trailing_space")
                        .and_then(Value::as_bool)
                        .unwrap_or(true),
                    &keep,
                    &ordinary,
                )))
            }
            "ordinary_words" => {
                let words = strings(&args["words"]);
                Ok(json!(
                    words
                        .into_iter()
                        .filter(|w| !w.is_empty()
                            && w.split_whitespace().all(|part| self
                                .spell
                                .as_mut()
                                .is_some_and(|s| s.is_word(&part.to_lowercase()))))
                        .collect::<Vec<_>>()
                ))
            }
            "selection_matches" => self
                .selection_matches(args.get("snapshot").unwrap_or(args))
                .map(Value::Bool),
            "select_recent" => self
                .select_recent(
                    args.get("snapshot").unwrap_or(args),
                    string(args, "text"),
                    cancelled,
                    deadline,
                )
                .map(Value::Bool),
            _ => Err(format!("unknown targeting method {method}")),
        }
    }

    fn focused(&self) -> Option<(IUIAutomationElement, Vec<i32>)> {
        // SAFETY: the native interface is used only by its owner thread.
        let element = unsafe { self.uia.GetFocusedElement() }.ok()?;
        // ARIA autocomplete keeps keyboard input in the editable combobox but
        // exposes its active suggestion as UIA focus. Use the owning editor's
        // identity so suggestion changes do not become destination changes.
        let element = self.autocomplete_editor(&element).unwrap_or(element);
        let identity = runtime_id(&element).unwrap_or_default();
        Some((element, identity))
    }

    fn autocomplete_editor(&self, focused: &IUIAutomationElement) -> Option<IUIAutomationElement> {
        // SAFETY: all COM objects remain on this worker's MTA. These queries
        // read only roles, relations, focus/protection flags and rectangles.
        unsafe {
            if focused.CurrentControlType().ok()? != UIA_ListItemControlTypeId
                || focused.CurrentIsPassword().ok()?.as_bool()
            {
                return None;
            }
            let walker = self.uia.RawViewWalker().ok()?;
            let mut list = walker.GetParentElement(focused).ok()?;
            let mut found_list = false;
            for _ in 0..8 {
                if list.CurrentControlType().ok()? == UIA_ListControlTypeId {
                    found_list = true;
                    break;
                }
                list = walker.GetParentElement(&list).ok()?;
            }
            if !found_list {
                return None;
            }
            let condition = self
                .uia
                .CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &VARIANT::from(UIA_ComboBoxControlTypeId.0),
                )
                .ok()?;
            let root = self.uia.ElementFromHandle(GetForegroundWindow()).ok()?;
            let candidates = root.FindAll(TreeScope_Descendants, &condition).ok()?;
            let count = candidates.Length().ok()?;
            if count > 64 {
                return None;
            }
            let mut editor = None;
            for index in 0..count {
                let candidate = candidates.GetElement(index).ok()?;
                if candidate.CurrentIsOffscreen().ok()?.as_bool()
                    || !candidate.CurrentIsEnabled().ok()?.as_bool()
                    || candidate.CurrentIsPassword().ok()?.as_bool()
                    || self.field(&candidate, false).is_none()
                {
                    continue;
                }
                let expanded = candidate
                    .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                        UIA_ExpandCollapsePatternId,
                    )
                    .and_then(|pattern| pattern.CurrentExpandCollapseState());
                if expanded.ok() != Some(ExpandCollapseState_Expanded) {
                    continue;
                }
                let Ok(controlled) = candidate.CurrentControllerFor() else {
                    continue;
                };
                let relations = controlled.Length().ok()?;
                if relations > 16 {
                    return None;
                }
                for relation in 0..relations {
                    if self
                        .uia
                        .CompareElements(&controlled.GetElement(relation).ok()?, &list)
                        .ok()?
                        .as_bool()
                    {
                        // Ambiguous ownership must retain the original focus,
                        // rather than silently choosing a different editor.
                        if editor.is_some() {
                            return None;
                        }
                        editor = Some(candidate.clone());
                        break;
                    }
                }
            }
            editor
        }
    }

    /// Focus metadata for delivery guards. Deliberately does not fetch a text
    /// pattern, selection, name, value, title, labels or nearby field content.
    fn identity(&self) -> Result<Value, String> {
        // SAFETY: these are borrowed native handles and owner-thread COM queries.
        let hwnd = unsafe { GetForegroundWindow() };
        let app = process_name(hwnd);
        let (identity, protected) = if let Some((focused, identity)) = self.focused() {
            let protected = unsafe { focused.CurrentIsPassword() }
                .map_err(|error| format!("read field protection status: {error}"))?
                .as_bool();
            (identity, protected)
        } else {
            (Vec::new(), false)
        };
        Ok(json!({"hwnd":hwnd_value(hwnd),"focus_id":identity,"protected":protected,"app":app}))
    }

    /// Confirm the requested window/field without reading any text content.
    fn target_matches(&self, target: &Value) -> Result<bool, String> {
        let hwnd = as_hwnd(&target["hwnd"]);
        // SAFETY: query-only foreground HWND read; HWND is borrowed.
        if hwnd.is_invalid() || unsafe { GetForegroundWindow() } != hwnd {
            return Ok(false);
        }
        let field = if target["text_field"].is_null() {
            None
        } else {
            Some(
                serde_json::from_value::<Field>(target["text_field"].clone())
                    .map_err(|error| format!("invalid target field snapshot: {error}"))?,
            )
        };
        let Some((focused, _)) = self.focused() else {
            return Ok(field.is_none());
        };
        // SAFETY: only the protection flag is queried on this interface's MTA.
        if unsafe { focused.CurrentIsPassword() }
            .map_err(|error| format!("read target protection status: {error}"))?
            .as_bool()
        {
            return Ok(false);
        }
        Ok(field.as_ref().is_none_or(|field| self.has_focus(field)))
    }

    fn field(&self, element: &IUIAutomationElement, cached: bool) -> Option<Field> {
        // SAFETY: all element properties are owned/query-only on the MTA.
        unsafe {
            // is_editable rejects nonfocusable controls before considering any
            // other property. Preserve that decision without querying six
            // unused properties on a focused noneditable top-level window.
            let focusable = if cached {
                element.CachedIsKeyboardFocusable().ok()?.as_bool()
            } else {
                element.CurrentIsKeyboardFocusable().ok()?.as_bool()
            };
            if !focusable {
                return None;
            }
            let (kind, rect, focusable, framework, has_value, has_text, read_only) = if cached {
                let boolean = |id: UIA_PROPERTY_ID| {
                    element
                        .GetCachedPropertyValue(id)
                        .ok()
                        .and_then(|v| bool::try_from(&v).ok())
                        .unwrap_or(false)
                };
                (
                    element.CachedControlType().ok()?.0,
                    element.CachedBoundingRectangle().ok()?,
                    focusable,
                    element.CachedFrameworkId().ok()?.to_string(),
                    boolean(UIA_IsValuePatternAvailablePropertyId),
                    boolean(UIA_IsTextPatternAvailablePropertyId),
                    boolean(UIA_ValueIsReadOnlyPropertyId),
                )
            } else {
                // Match the Python baseline's availability metadata. Acquire
                // a pattern interface only for an operation that needs it,
                // rather than probing unsupported interfaces on every field.
                let boolean = |id: UIA_PROPERTY_ID| {
                    element
                        .GetCurrentPropertyValue(id)
                        .ok()
                        .and_then(|v| bool::try_from(&v).ok())
                        .unwrap_or(false)
                };
                (
                    element.CurrentControlType().ok()?.0,
                    element.CurrentBoundingRectangle().ok()?,
                    focusable,
                    element.CurrentFrameworkId().ok()?.to_string(),
                    boolean(UIA_IsValuePatternAvailablePropertyId),
                    boolean(UIA_IsTextPatternAvailablePropertyId),
                    boolean(UIA_ValueIsReadOnlyPropertyId),
                )
            };
            let rect = [
                rect.left,
                rect.top,
                rect.right.saturating_sub(rect.left),
                rect.bottom.saturating_sub(rect.top),
            ];
            is_editable(
                kind, focusable, has_value, read_only, has_text, &framework, rect,
            )
            .then_some(Field { rect })
        }
    }

    fn find_fields(&self, hwnd: HWND) -> Result<Vec<Field>, String> {
        // SAFETY: root and array interfaces are released on the same MTA.
        unsafe {
            let root = self
                .uia
                .ElementFromHandle(hwnd)
                .map_err(|e| format!("find target root: {e}"))?;
            let found = root
                .FindAllBuildCache(TreeScope_Descendants, &self.condition, &self.cache)
                .map_err(|e| format!("find editable fields: {e}"))?;
            let length = found.Length().map_err(|e| e.to_string())?.min(4096);
            Ok((0..length)
                .filter_map(|i| found.GetElement(i).ok().and_then(|e| self.field(&e, true)))
                .collect())
        }
    }

    fn resolve(&self, x: i32, y: i32) -> Result<Value, String> {
        // SAFETY: Win32 queries use borrowed HWND/monitor handles.
        let (monitor, foreground) = unsafe {
            (
                MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST),
                GetForegroundWindow(),
            )
        };
        let focused = self.focused();
        let identity = focused
            .as_ref()
            .map(|(_, id)| id.clone())
            .unwrap_or_default();
        if !foreground.is_invalid()
            && unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST) } == monitor
            && focused
                .as_ref()
                .is_some_and(|(element, _)| self.field(element, false).is_some())
        {
            return Ok(
                json!({"hwnd":hwnd_value(foreground),"app":process_name(foreground),"reason":"focused field","keep_focus":true,"text_field":null,"focus_id":identity,"point":[x,y]}),
            );
        }
        let mut hwnd = root_window_at(x, y);
        if !app_window(hwnd) {
            hwnd = if app_window(foreground)
                && unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST) } == monitor
            {
                foreground
            } else {
                top_window_on_monitor(monitor)
            };
        }
        if hwnd.is_invalid() {
            return Ok(Value::Null);
        }
        let mut fields = self.find_fields(hwnd)?;
        if fields.is_empty() {
            // Chromium builds accessibility lazily. Querying the pointer once
            // wakes the provider, matching the source's bounded retry.
            unsafe {
                let _ = self.uia.ElementFromPoint(POINT { x, y });
            }
            std::thread::sleep(Duration::from_millis(80));
            fields = self.find_fields(hwnd)?;
        }
        let field = nearest(&fields, x, y);
        if field.is_none() && hwnd == foreground {
            return Ok(Value::Null);
        }
        Ok(
            json!({"hwnd":hwnd_value(hwnd),"app":process_name(hwnd),"reason":if field.is_some(){format!("nearest of {} fields",fields.len())}else{"window only".to_owned()},"keep_focus":false,"text_field":field,"focus_id":identity,"point":[x,y]}),
        )
    }

    fn read_context(
        &self,
        before_limit: i32,
        after_limit: i32,
        selected_limit: i32,
        single: bool,
    ) -> Result<Option<Value>, String> {
        let Some((element, _)) = self.focused() else {
            return Ok(None);
        };
        if self.field(&element, false).is_none() {
            return Ok(None);
        }
        // SAFETY: text ranges stay inside this owner-thread call. No password
        // text is read, and all three range reads have explicit size bounds.
        unsafe {
            if element
                .CurrentIsPassword()
                .map_err(|e| e.to_string())?
                .as_bool()
            {
                return Ok(None);
            }
            let Ok(text) =
                element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            else {
                return Ok(None);
            };
            let selection = text.GetSelection().map_err(|e| e.to_string())?;
            let length = selection.Length().map_err(|e| e.to_string())?;
            if length == 0 || (single && length != 1) {
                return Ok(None);
            }
            let selected = selection.GetElement(0).map_err(|e| e.to_string())?;
            let before = selected.Clone().map_err(|e| e.to_string())?;
            before
                .MoveEndpointByRange(
                    TextPatternRangeEndpoint_End,
                    &selected,
                    TextPatternRangeEndpoint_Start,
                )
                .map_err(|e| e.to_string())?;
            before
                .MoveEndpointByUnit(
                    TextPatternRangeEndpoint_Start,
                    TextUnit_Character,
                    -before_limit,
                )
                .map_err(|e| e.to_string())?;
            let after = selected.Clone().map_err(|e| e.to_string())?;
            after
                .MoveEndpointByRange(
                    TextPatternRangeEndpoint_Start,
                    &selected,
                    TextPatternRangeEndpoint_End,
                )
                .map_err(|e| e.to_string())?;
            after
                .MoveEndpointByUnit(
                    TextPatternRangeEndpoint_End,
                    TextUnit_Character,
                    after_limit,
                )
                .map_err(|e| e.to_string())?;
            Ok(Some(
                json!({"before":before.GetText(before_limit).map_err(|e|e.to_string())?.to_string(),"after":after.GetText(after_limit).map_err(|e|e.to_string())?.to_string(),"selected":selected.GetText(selected_limit).map_err(|e|e.to_string())?.to_string()}),
            ))
        }
    }

    /// Read one editable field, independently of caret movement. In Chromium,
    /// TextPattern ranges can extend into the surrounding page; ValuePattern
    /// supplies the focused editor's own content instead. Native text-only
    /// controls use a bounded range whose enclosing element must be that field.
    fn correction_context(&self, target: Option<&Value>) -> Result<Value, String> {
        let hwnd = unsafe { GetForegroundWindow() };
        let mut result = json!({"hwnd":hwnd_value(hwnd),"focus_id":[],"app":process_name(hwnd),
            "protected":false,"text_available":false,"field_text":""});
        if let Some(target) = target.filter(|v| !v.is_null())
            && as_hwnd(&target["hwnd"]) != hwnd
        {
            return Ok(result);
        }
        let Some((mut element, _)) = self.focused() else {
            return Ok(result);
        };
        // SAFETY: COM objects remain on this MTA. Walk only a few ancestors of
        // the focused node, never siblings or unrelated windows/documents.
        unsafe {
            let walker = self.uia.RawViewWalker().map_err(|e| e.to_string())?;
            let root = self
                .uia
                .ElementFromHandle(hwnd)
                .map_err(|e| e.to_string())?;
            let mut found = false;
            for _ in 0..6 {
                if element
                    .CurrentIsPassword()
                    .map_err(|e| e.to_string())?
                    .as_bool()
                {
                    result["protected"] = json!(true);
                    return Ok(result);
                }
                if self
                    .uia
                    .CompareElements(&element, &root)
                    .map_err(|e| e.to_string())?
                    .as_bool()
                {
                    break;
                }
                if self.field(&element, false).is_some() {
                    found = true;
                    break;
                }
                let Ok(parent) = walker.GetParentElement(&element) else {
                    break;
                };
                element = parent;
            }
            if !found {
                return Ok(result);
            }
            let identity = runtime_id(&element).unwrap_or_default();
            result["focus_id"] = json!(identity);
            if identity.is_empty() {
                return Ok(result);
            }
            if let Some(target) = target.filter(|v| !v.is_null())
                && target["focus_id"].is_array()
                && target["focus_id"] != result["focus_id"]
            {
                return Ok(result);
            }
            let text = if let Ok(value) =
                element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            {
                if value
                    .CurrentIsReadOnly()
                    .map_err(|e| e.to_string())?
                    .as_bool()
                {
                    return Ok(result);
                }
                value.CurrentValue().map_err(|e| e.to_string())?.to_string()
            } else if let Ok(pattern) =
                element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            {
                let range = pattern.DocumentRange().map_err(|e| e.to_string())?;
                let owner = range.GetEnclosingElement().map_err(|e| e.to_string())?;
                if !self
                    .uia
                    .CompareElements(&owner, &element)
                    .map_err(|e| e.to_string())?
                    .as_bool()
                {
                    return Ok(result);
                }
                range
                    .GetText(12_001)
                    .map_err(|e| e.to_string())?
                    .to_string()
            } else {
                return Ok(result);
            };
            if text.chars().count() <= 12_000 {
                result["field_text"] = json!(text);
                result["text_available"] = json!(true);
            }
        }
        Ok(result)
    }

    fn writing_context(&self, target: Option<&Value>, richer: bool) -> Result<Value, String> {
        let hwnd = unsafe { GetForegroundWindow() };
        let app = process_name(hwnd);
        let mut result = json!({"before":"","after":"","selected":"","app":app,"title":"","hwnd":hwnd_value(hwnd),"focus_id":[],"protected":false,"site":"","category":"other","visible":""});
        if let Some(target) = target.filter(|v| !v.is_null())
            && as_hwnd(&target["hwnd"]) != hwnd
        {
            result["app"] = target["app"].clone();
            result["hwnd"] = json!(0);
            return Ok(result);
        }
        let Some((focused, identity)) = self.focused() else {
            return Ok(result);
        };
        result["focus_id"] = json!(identity);
        if unsafe { focused.CurrentIsPassword() }
            .map_err(|e| e.to_string())?
            .as_bool()
        {
            result["protected"] = json!(true);
            return Ok(result);
        }
        if let Some(context) = self.read_context(1600, 600, 12001, true)? {
            for key in ["before", "after", "selected"] {
                result[key] = context[key].clone();
            }
        }
        let title = unsafe {
            self.uia
                .ElementFromHandle(hwnd)
                .and_then(|e| e.CurrentName())
        }
        .map(|s| s.to_string())
        .unwrap_or_default();
        let (address, visible) = if richer {
            self.active_labels(hwnd, &focused)
        } else {
            (String::new(), String::new())
        };
        let (site, category) = herro_core::app_context::classify(&app, &title, &address);
        result["title"] = json!(title);
        result["site"] = json!(site);
        result["category"] = json!(category);
        result["visible"] = json!(visible);
        Ok(result)
    }

    fn active_labels(&self, hwnd: HWND, focused: &IUIAutomationElement) -> (String, String) {
        let deadline = Instant::now() + Duration::from_millis(200);
        let mut address = String::new();
        let mut pieces = Vec::new();
        // SAFETY: traversal stays in the active window; bounds limit count,
        // depth and output, and protected/offscreen nodes are never read.
        unsafe {
            let Ok(walker) = self.uia.ControlViewWalker() else {
                return (address, String::new());
            };
            let Ok(root) = self.uia.ElementFromHandle(hwnd) else {
                return (address, String::new());
            };
            if ["chrome", "msedge", "firefox", "brave", "vivaldi", "opera"]
                .contains(&process_name(hwnd).to_lowercase().as_str())
            {
                let names = [
                    "Address and search bar",
                    "Address bar",
                    "Search or enter address",
                ]
                .iter()
                .filter_map(|name| {
                    self.uia
                        .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(*name))
                        .ok()
                        .map(Some)
                })
                .collect::<Vec<_>>();
                let found = (|| -> windows::core::Result<IUIAutomationElement> {
                    let names = self.uia.CreateOrConditionFromNativeArray(&names)?;
                    let kind = self.uia.CreatePropertyCondition(
                        UIA_ControlTypePropertyId,
                        &VARIANT::from(50004i32),
                    )?;
                    let visible = self.uia.CreatePropertyCondition(
                        UIA_IsOffscreenPropertyId,
                        &VARIANT::from(false),
                    )?;
                    let condition = self.uia.CreateAndConditionFromNativeArray(&[
                        Some(names),
                        Some(kind),
                        Some(visible),
                    ])?;
                    root.FindFirst(TreeScope_Descendants, &condition)
                })();
                if let Ok(node) = found
                    && !node
                        .CurrentIsPassword()
                        .map(|v| v.as_bool())
                        .unwrap_or(true)
                    && let Ok(value) = node
                        .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                        .and_then(|p| p.CurrentValue())
                {
                    address = safe_address(&value.to_string()).chars().take(240).collect();
                }
            }
            let mut neighborhood = focused.clone();
            let mut parent = focused.clone();
            for _ in 0..6 {
                if Instant::now() >= deadline {
                    break;
                }
                let Ok(next) = walker.GetParentElement(&parent) else {
                    break;
                };
                let kind = next.CurrentControlType().map(|v| v.0).unwrap_or(50032);
                if kind == 50032 {
                    break;
                }
                neighborhood = next.clone();
                parent = next;
                if kind == 50030 {
                    break;
                }
            }
            let mut pending = vec![(neighborhood, 0usize)];
            let mut count = 0;
            let mut chars = 0;
            while count < 70 && chars < 1800 && Instant::now() < deadline {
                let Some((node, depth)) = pending.pop() else {
                    break;
                };
                count += 1;
                if node
                    .CurrentIsOffscreen()
                    .map(|v| v.as_bool())
                    .unwrap_or(true)
                    || node
                        .CurrentIsPassword()
                        .map(|v| v.as_bool())
                        .unwrap_or(true)
                {
                    continue;
                }
                let kind = node.CurrentControlType().map(|v| v.0).unwrap_or(0);
                if [50020, 50005].contains(&kind)
                    && let Ok(name) = node.CurrentName()
                {
                    let name = name.to_string();
                    if !name.trim().is_empty() {
                        let piece: String = name.chars().take(180).collect();
                        chars += piece.chars().count();
                        if !pieces.contains(&piece) {
                            pieces.push(piece);
                        }
                    }
                }
                if depth < 6 {
                    let mut children = Vec::new();
                    let mut child = walker.GetFirstChildElement(&node).ok();
                    while children.len() < 16 && Instant::now() < deadline {
                        let Some(current) = child else {
                            break;
                        };
                        child = walker.GetNextSiblingElement(&current).ok();
                        children.push((current, depth + 1));
                    }
                    pending.extend(children.into_iter().rev());
                }
            }
        }
        (address, pieces.join("\n").chars().take(1800).collect())
    }

    fn selection_matches(&self, snapshot: &Value) -> Result<bool, String> {
        if flag(snapshot, "protected")
            || string(snapshot, "selected").is_empty()
            || unsafe { GetForegroundWindow() } != as_hwnd(&snapshot["hwnd"])
        {
            return Ok(false);
        }
        let Some((_, identity)) = self.focused() else {
            return Ok(false);
        };
        if identity.is_empty() || json!(identity) != snapshot["focus_id"] {
            return Ok(false);
        }
        let ctx = self.read_context(1600, 600, 12001, true)?;
        Ok(ctx.is_some_and(|ctx| {
            ["before", "after", "selected"]
                .iter()
                .all(|key| ctx[*key] == snapshot[*key])
        }))
    }

    fn select_recent(
        &self,
        snapshot: &Value,
        text: &str,
        cancelled: &AtomicBool,
        deadline: Instant,
    ) -> Result<bool, String> {
        if flag(snapshot, "protected")
            || unsafe { GetForegroundWindow() } != as_hwnd(&snapshot["hwnd"])
        {
            return Ok(false);
        }
        let Some((focused, identity)) = self.focused() else {
            return Ok(false);
        };
        if identity.is_empty() || json!(identity) != snapshot["focus_id"] {
            return Ok(false);
        }
        let Some(ctx) = self.read_context(1600, 600, 12001, true)? else {
            return Ok(false);
        };
        if !string(&ctx, "selected").is_empty()
            || ctx["before"] != snapshot["before"]
            || ctx["after"] != snapshot["after"]
            || !string(&ctx, "before").ends_with(text)
        {
            return Ok(false);
        }
        // SAFETY: selection mutation is permitted only for the current field,
        // exact recent span and an unexpired, noncancelled request.
        unsafe {
            let pattern = focused
                .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                .map_err(|e| e.to_string())?;
            let span = pattern
                .GetSelection()
                .and_then(|s| s.GetElement(0))
                .and_then(|s| s.Clone())
                .map_err(|e| e.to_string())?;
            let count = i32::try_from(text.chars().count()).map_err(|_| "restore text too long")?;
            span.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -count)
                .map_err(|e| e.to_string())?;
            if span.GetText(-1).map_err(|e| e.to_string())? != text
                || cancelled.load(Ordering::Acquire)
                || Instant::now() >= deadline
            {
                return Ok(false);
            }
            span.Select().map_err(|e| e.to_string())?;
        }
        Ok(true)
    }

    fn has_focus(&self, field: &Field) -> bool {
        let Some((element, _)) = self.focused() else {
            return false;
        };
        // SAFETY: query-only access to owner-thread interface.
        let Ok(rect) = (unsafe { element.CurrentBoundingRectangle() }) else {
            return false;
        };
        let [left, top, width, height] = field.rect;
        rect.right > rect.left
            && left <= rect.left
            && top <= rect.top
            && i64::from(rect.right) <= i64::from(left) + i64::from(width)
            && i64::from(rect.bottom) <= i64::from(top) + i64::from(height)
    }

    fn activate(
        &self,
        target: &Value,
        cancelled: &AtomicBool,
        deadline: Instant,
    ) -> Result<String, String> {
        let alive = || !cancelled.load(Ordering::Acquire) && Instant::now() < deadline;
        if flag(target, "keep_focus") || !alive() {
            return Ok(String::new());
        }
        if let Some((element, identity)) = self.focused()
            && json!(identity) != target["focus_id"]
            && self.field(&element, false).is_some()
        {
            return Ok(String::new());
        }
        let hwnd = as_hwnd(&target["hwnd"]);
        if hwnd.is_invalid() {
            return Ok(String::new());
        }
        let mut moved = String::new();
        // SAFETY: focus/input actions require a live request and validated HWND.
        // Dummy key is the source's unassigned menu-suppression/foreground cue.
        if unsafe { GetForegroundWindow() } != hwnd && alive() {
            unsafe {
                keybd_event(0xE8, 0, KEYBD_EVENT_FLAGS(0), 0);
                keybd_event(0xE8, 0, KEYEVENTF_KEYUP, 0);
                let _ = SetForegroundWindow(hwnd);
            }
            let focus_deadline = deadline.min(Instant::now() + Duration::from_millis(400));
            while unsafe { GetForegroundWindow() } != hwnd
                && Instant::now() < focus_deadline
                && alive()
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            if unsafe { GetForegroundWindow() } != hwnd {
                return Ok(String::new());
            }
            moved = "window".into();
        }
        let mut field: Option<Field> = serde_json::from_value(target["text_field"].clone()).ok();
        if field.is_none() && moved == "window" {
            if self
                .focused()
                .is_some_and(|(element, _)| self.field(&element, false).is_some())
            {
                return Ok(moved);
            }
            let x = target["point"][0].as_i64().unwrap_or(0) as i32;
            let y = target["point"][1].as_i64().unwrap_or(0) as i32;
            field = nearest(&self.find_fields(hwnd).unwrap_or_default(), x, y);
        }
        let Some(field) = field else {
            return Ok(moved);
        };
        if self.has_focus(&field) || !alive() {
            return Ok(moved);
        }
        let (x, y) = field.center();
        unsafe {
            if alive()
                && let Ok(element) = self.uia.ElementFromPoint(POINT { x, y })
            {
                let _ = element.SetFocus();
            }
        }
        std::thread::sleep(Duration::from_millis(50));
        if !self.has_focus(&field) {
            if !alive() || root_window_at(x, y) != hwnd {
                return Ok(moved);
            }
            click(x, y, cancelled, deadline)?;
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(if self.has_focus(&field) {
            "field".into()
        } else {
            moved
        })
    }
}

fn runtime_id(element: &IUIAutomationElement) -> Option<Vec<i32>> {
    // SAFETY: GetRuntimeId returns an owned SAFEARRAY of i32. We read bounded
    // elements with SAFEARRAY APIs and destroy the allocation on this same MTA.
    unsafe {
        let array = element.GetRuntimeId().ok()?;
        if array.is_null() {
            return None;
        }
        let result = (|| {
            let low = SafeArrayGetLBound(array, 1).ok()?;
            let high = SafeArrayGetUBound(array, 1).ok()?;
            if high.checked_sub(low)?.checked_add(1)? > 64 {
                return None;
            }
            (low..=high)
                .map(|index| {
                    let mut value = 0i32;
                    SafeArrayGetElement(array, &index, (&mut value as *mut i32).cast()).ok()?;
                    Some(value)
                })
                .collect::<Option<Vec<_>>>()
        })();
        let _ = SafeArrayDestroy(array);
        result
    }
}

fn safe_address(value: &str) -> String {
    let value = value
        .split_once("://")
        .map(|(_, tail)| tail)
        .unwrap_or(value);
    let value = value.split(['?', '#']).next().unwrap_or("");
    let (host, path) = value.split_once('/').unwrap_or((value, ""));
    let host = host
        .rsplit('@')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("");
    if host.is_empty() {
        String::new()
    } else if path.is_empty() {
        host.to_owned()
    } else {
        format!("{host}/{path}")
    }
}

fn click(x: i32, y: i32, cancelled: &AtomicBool, deadline: Instant) -> Result<(), String> {
    let back = cursor_pos()?;
    if cancelled.load(Ordering::Acquire) || Instant::now() >= deadline {
        return Err("target click expired".into());
    }
    // SAFETY: caller verified the target root at these coordinates. Mouse up
    // always follows mouse down, and the original pointer location is restored.
    unsafe {
        SetCursorPos(x, y).map_err(|e| format!("move pointer to target: {e}"))?;
        std::thread::sleep(Duration::from_millis(10));
        if !cancelled.load(Ordering::Acquire) && Instant::now() < deadline {
            mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
            std::thread::sleep(Duration::from_millis(10));
            mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
        }
        let _ = SetCursorPos(back.0, back.1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Barrier, atomic::AtomicUsize};

    #[test]
    fn cancelled_queued_operation_cannot_mutate() {
        let (sender, incoming) = mpsc::sync_channel::<Job>(1);
        let targeter = Targeter { jobs: sender };
        let cancelled = Arc::new(AtomicBool::new(false));
        let queued = Arc::new(Barrier::new(2));
        let proceed = Arc::new(Barrier::new(2));
        let changes = Arc::new(AtomicUsize::new(0));
        let worker = {
            let queued = queued.clone();
            let proceed = proceed.clone();
            let changes = changes.clone();
            std::thread::spawn(move || {
                let job = incoming.recv().expect("queued operation");
                queued.wait();
                proceed.wait();
                let result = run_if_live(&job.cancelled, job.deadline, || {
                    changes.fetch_add(1, Ordering::SeqCst);
                    Ok(json!("mutated"))
                });
                job.response.send(result).expect("send operation result");
            })
        };
        let request = {
            let cancelled = cancelled.clone();
            std::thread::spawn(move || {
                targeter.dispatch_with_cancel("activate", &json!({}), cancelled)
            })
        };
        queued.wait();
        cancelled.store(true, Ordering::Release);
        proceed.wait();
        assert!(request.join().expect("request joins").is_err());
        worker.join().expect("queue worker joins");
        assert_eq!(changes.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn expired_operation_does_not_run() {
        let cancelled = AtomicBool::new(false);
        let changes = AtomicUsize::new(0);
        let result = run_if_live(&cancelled, Instant::now() - Duration::from_secs(1), || {
            changes.fetch_add(1, Ordering::SeqCst);
            Ok(Value::Null)
        });
        assert!(result.is_err());
        assert_eq!(changes.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn previously_cancelled_request_never_enters_queue() {
        let (sender, incoming) = mpsc::sync_channel::<Job>(1);
        let targeter = Targeter { jobs: sender };
        let cancelled = Arc::new(AtomicBool::new(true));
        assert!(
            targeter
                .dispatch_with_cancel("activate", &json!({}), cancelled)
                .is_err()
        );
        assert!(incoming.try_recv().is_err());
    }

    #[test]
    fn field_distance_matches_python() {
        assert_eq!(distance([100, 100, 200, 50], 303, 154), 5.0);
        assert_eq!(distance([100, 100, 200, 50], 150, 120), 0.0);
    }
    #[test]
    fn innermost_field_wins() {
        let fields = vec![
            Field {
                rect: [0, 0, 1000, 1000],
            },
            Field {
                rect: [100, 100, 300, 40],
            },
        ];
        assert_eq!(nearest(&fields, 150, 120), Some(fields[1].clone()));
        assert_eq!(nearest(&[], 0, 0), None);
    }
    #[test]
    fn editable_patterns_match_python() {
        let r = [0, 0, 300, 30];
        assert!(is_editable(50004, true, true, false, true, "Chrome", r));
        assert!(!is_editable(50030, true, true, true, true, "Chrome", r));
        assert!(is_editable(50030, true, false, false, true, "Win32", r));
        assert!(!is_editable(50030, true, false, false, true, "Chrome", r));
        assert!(is_editable(50003, true, true, false, false, "Win32", r));
        assert!(!is_editable(50000, true, true, false, false, "Qt", r));
    }
    #[test]
    fn address_drops_query_and_fragment() {
        assert_eq!(
            safe_address("https://mail.google.com/mail/u/0?private=x#inbox"),
            "mail.google.com/mail/u/0"
        );
    }

    #[test]
    #[ignore = "explicit native Windows COM/spelling smoke; reads no desktop fields"]
    fn native_com_and_spelling_without_desktop_reads() {
        let targeter = Targeter::new().expect("native UI Automation initializes");
        let ordinary = targeter
            .dispatch(
                "ordinary_words",
                &json!({"words":["quick", "hello", "zqxjkvv"]}),
            )
            .expect("native spelling query completes");
        let words = ordinary.as_array().expect("spelling results are an array");
        assert!(words.contains(&json!("quick")));
        assert!(words.contains(&json!("hello")));
        assert!(!words.contains(&json!("zqxjkvv")));
    }

    #[test]
    #[ignore = "explicit native focus-metadata smoke; reads no field text"]
    fn native_identity_has_only_focus_metadata() {
        let targeter = Targeter::new().expect("native UI Automation initializes");
        let identity = targeter
            .dispatch("identity", &json!({}))
            .expect("focus metadata");
        let fields = identity.as_object().expect("identity object");
        assert_eq!(fields.len(), 4);
        assert!(identity["hwnd"].is_u64());
        assert!(identity["focus_id"].is_array());
        assert!(identity["protected"].is_boolean());
        assert!(identity["app"].is_string());
    }

    #[test]
    #[ignore = "requires an explicitly focused ordinary editable field; reads metadata only"]
    fn native_plain_focus_is_unchanged() {
        // SAFETY: this test owns the apartment and drops interfaces before it.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            {
                let worker = Worker::new().unwrap();
                let raw = worker.uia.GetFocusedElement().unwrap();
                assert!(worker.field(&raw, false).is_some());
                assert_ne!(raw.CurrentControlType().unwrap(), UIA_ListItemControlTypeId);
                assert!(worker.autocomplete_editor(&raw).is_none());
                let (focused, identity) = worker.focused().unwrap();
                assert!(
                    worker
                        .uia
                        .CompareElements(&raw, &focused)
                        .unwrap()
                        .as_bool()
                );
                assert_eq!(Some(identity), runtime_id(&raw));
            }
            CoUninitialize();
        }
    }

    #[test]
    #[ignore = "requires an explicitly focused autocomplete suggestion; reads metadata only"]
    fn native_autocomplete_focus_uses_controlling_editor() {
        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) {
                // SAFETY: all worker interfaces drop before this guard.
                unsafe { CoUninitialize() };
            }
        }
        // SAFETY: this test owns its COM apartment and never sends input.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            let _apartment = Apartment;
            let worker = Worker::new().unwrap();
            let raw = worker.uia.GetFocusedElement().unwrap();
            assert_eq!(raw.CurrentControlType().unwrap(), UIA_ListItemControlTypeId);
            let owner = worker
                .autocomplete_editor(&raw)
                .expect("unique writable owner");
            let (focused, identity) = worker.focused().unwrap();
            assert!(
                worker
                    .uia
                    .CompareElements(&owner, &focused)
                    .unwrap()
                    .as_bool()
            );
            let field = worker.field(&owner, false).unwrap();
            assert!(worker.has_focus(&field));
            let (x, y) = field.center();
            let target = worker.resolve(x, y).unwrap();
            assert_eq!(target["keep_focus"], true);
            assert_eq!(target["focus_id"], json!(identity));
            assert!(worker.target_matches(&target).unwrap());
            assert_eq!(worker.identity().unwrap()["focus_id"], json!(identity));
            println!(
                "{}",
                json!({"owner_id":identity,"keep_focus":true,"target_matches":true})
            );
        }
    }
}
