//! Finds and reads the text field that will receive a dictation, using the
//! macOS accessibility service. It answers the same requests as the Windows
//! version. All requests run on one thread, and a request that timed out can
//! no longer move the focus, click or select anything.
//!
//! Password fields are recognized by their type and are never read.
use super::ffi::{self, CFRange, CGPoint, CGSize, Cf, Window};
use super::spell::SpellChecker;
use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, SyncSender},
};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub rect: [i32; 4],
}

impl Field {
    fn center(&self) -> (i32, i32) {
        let [x, y, w, h] = self.rect;
        (x + w / 2, y + h / 2)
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
    let area = |field: &Field| i64::from(field.rect[2]) * i64::from(field.rect[3]);
    fields
        .iter()
        .min_by(|a, b| {
            distance(a.rect, x, y)
                .total_cmp(&distance(b.rect, x, y))
                .then_with(|| area(a).cmp(&area(b)))
        })
        .cloned()
}

/// What a control must look like before Herro may put text in it.
pub fn is_editable(role: &str, enabled: bool, can_write: bool, rect: [i32; 4]) -> bool {
    enabled
        && can_write
        && rect[2] >= 4
        && rect[3] >= 4
        && matches!(
            role,
            "AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField"
        )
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
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

pub fn cursor_pos() -> Result<(i32, i32), String> {
    // SAFETY: a null source is allowed, and the new event is released by Cf.
    let point = unsafe {
        let event = Cf::owned(ffi::CGEventCreate(std::ptr::null()))
            .ok_or("read the pointer position failed")?;
        ffi::CGEventGetLocation(event.raw())
    };
    Ok((point.x as i32, point.y as i32))
}

fn trusted() -> bool {
    // SAFETY: a plain permission query.
    unsafe { ffi::AXIsProcessTrusted() != 0 }
}

fn own(pid: i32) -> bool {
    pid as u32 == std::process::id()
}

/// The app that gets the keys. NSWorkspace hears about a change only when the
/// main thread is free, so check with the app itself.
fn front_pid() -> Option<i32> {
    let known = NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|app| app.processIdentifier())
        .filter(|pid| *pid > 0);
    let in_front = |pid: i32| {
        // Herro must not ask itself questions through the accessibility service.
        !own(pid)
            && Element::app(pid)
                .and_then(|app| app.get("AXFrontmost"))
                .is_some_and(|front| front == Cf::yes())
    };
    if known.is_some_and(|pid| own(pid) || !trusted() || in_front(pid)) {
        return known;
    }
    let windows = ffi::windows();
    let mut asked = HashSet::new();
    let mut apps = windows
        .iter()
        .filter(|window| window.layer == 0)
        .map(|window| window.pid);
    let found = apps
        .clone()
        .find(|pid| trusted() && asked.insert(*pid) && in_front(*pid));
    found.or(known).or_else(|| apps.next())
}

fn app_name(pid: i32) -> String {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
        .and_then(|app| app.localizedName())
        .map(|name| name.to_string())
        .unwrap_or_default()
}

pub fn foreground_app() -> String {
    front_pid().map(app_name).unwrap_or_default()
}

/// Browsers made from Chromium. They all keep quiet about their pages.
fn is_browser(pid: i32) -> bool {
    const NAMES: [&str; 8] = [
        "com.google.chrome",
        "org.chromium.",
        "com.microsoft.edgemac",
        "com.brave.browser",
        "company.thebrowser.",
        "com.vivaldi.",
        "com.operasoftware.",
        "com.openai.atlas",
    ];
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
        .and_then(|app| app.bundleIdentifier())
        .map(|id| id.to_string().to_lowercase())
        .is_some_and(|id| NAMES.iter().any(|name| id.starts_with(name)))
}

fn window_of(pid: i32) -> u64 {
    // Herro must not ask itself questions through the accessibility service.
    if trusted()
        && !own(pid)
        && let Some(id) = Element::app(pid)
            .and_then(|app| app.element("AXFocusedWindow"))
            .and_then(|window| window.window_id())
    {
        return id;
    }
    let windows = ffi::windows();
    let mut mine = windows.iter().filter(|window| window.pid == pid);
    mine.clone()
        .find(|window| window.layer == 0)
        .or_else(|| mine.next())
        .map_or(0, |window| window.id)
}

pub fn foreground_window() -> u64 {
    front_pid().map_or(0, window_of)
}

/// One control, window or app in the accessibility tree.
#[derive(Clone, PartialEq)]
struct Element(Cf);

impl Element {
    fn app(pid: i32) -> Option<Self> {
        // SAFETY: returns a new reference that this value owns.
        let element = unsafe { Cf::owned(ffi::AXUIElementCreateApplication(pid)) }?;
        // SAFETY: the element is valid. A frozen app must not freeze Herro.
        unsafe { ffi::AXUIElementSetMessagingTimeout(element.raw(), 0.4) };
        Some(Self(element))
    }

    fn get(&self, name: &str) -> Option<Cf> {
        let mut value = std::ptr::null();
        // SAFETY: on success `value` holds a new reference, which Cf owns.
        unsafe {
            let status = ffi::AXUIElementCopyAttributeValue(
                self.0.raw(),
                Cf::string(name).raw(),
                &mut value,
            );
            if status == 0 { Cf::owned(value) } else { None }
        }
    }

    fn element(&self, name: &str) -> Option<Self> {
        self.get(name).map(Self)
    }

    fn text(&self, name: &str) -> Option<String> {
        self.get(name)?.text()
    }

    fn children(&self, limit: usize) -> Vec<Self> {
        self.get("AXChildren")
            .map(|list| list.items(limit).into_iter().map(Self).collect())
            .unwrap_or_default()
    }

    fn set(&self, name: &str, value: &Cf) -> bool {
        // SAFETY: both references stay valid for the call.
        unsafe {
            ffi::AXUIElementSetAttributeValue(self.0.raw(), Cf::string(name).raw(), value.raw())
                == 0
        }
    }

    fn can_set(&self, name: &str) -> bool {
        let mut settable = 0u8;
        // SAFETY: writes one byte.
        let status = unsafe {
            ffi::AXUIElementIsAttributeSettable(self.0.raw(), Cf::string(name).raw(), &mut settable)
        };
        status == 0 && settable != 0
    }

    fn perform(&self, action: &str) {
        // SAFETY: both references stay valid for the call.
        unsafe { ffi::AXUIElementPerformAction(self.0.raw(), Cf::string(action).raw()) };
    }

    fn value<T: Default>(&self, name: &str, kind: u32) -> Option<T> {
        let value = self.get(name)?;
        let mut out = T::default();
        // SAFETY: `kind` matches T at each call below. The service refuses a
        // value of another kind and leaves `out` alone.
        let read = unsafe { ffi::AXValueGetValue(value.raw(), kind, (&raw mut out).cast()) };
        (read != 0).then_some(out)
    }

    fn rect(&self) -> Option<[i32; 4]> {
        let at: CGPoint = self.value("AXPosition", ffi::AX_POINT)?;
        let size: CGSize = self.value("AXSize", ffi::AX_SIZE)?;
        Some([
            at.x as i32,
            at.y as i32,
            size.width as i32,
            size.height as i32,
        ])
    }

    fn window_id(&self) -> Option<u64> {
        let mut id = 0u32;
        // SAFETY: writes one window number.
        let status = unsafe { ffi::_AXUIElementGetWindow(self.0.raw(), &mut id) };
        (status == 0 && id != 0).then_some(u64::from(id))
    }

    fn pid(&self) -> i32 {
        let mut pid = 0;
        // SAFETY: writes one process number.
        unsafe { ffi::AXUIElementGetPid(self.0.raw(), &mut pid) };
        pid
    }

    fn protected(&self) -> bool {
        self.text("AXSubrole").as_deref() == Some("AXSecureTextField")
    }

    fn field(&self) -> Option<Field> {
        self.field_as(&self.text("AXRole")?)
    }

    fn field_as(&self, role: &str) -> Option<Field> {
        // Check the cheap part first. Most controls stop here.
        if !is_editable(role, true, true, [0, 0, 4, 4]) {
            return None;
        }
        let enabled = self.get("AXEnabled").is_none_or(|on| on == Cf::yes());
        let rect = self.rect()?;
        let can_write = self.can_set("AXValue") || self.can_set("AXSelectedText");
        is_editable(role, enabled, can_write, rect).then_some(Field { rect })
    }

    /// The same field gives the same numbers on every request.
    fn identity(&self) -> Vec<i64> {
        vec![i64::from(self.pid()), self.0.hash()]
    }

    fn text_in(&self, start: isize, end: isize) -> Option<Vec<u16>> {
        if end <= start {
            return Some(Vec::new());
        }
        let range = CFRange {
            location: start,
            length: end - start,
        };
        let mut found = std::ptr::null();
        // SAFETY: the range value is owned here for the whole call, and on
        // success `found` holds a new reference, which Cf owns.
        let units = unsafe {
            let range = Cf::owned(ffi::AXValueCreate(ffi::AX_RANGE, (&raw const range).cast()))?;
            let status = ffi::AXUIElementCopyParameterizedAttributeValue(
                self.0.raw(),
                Cf::string("AXStringForRange").raw(),
                range.raw(),
                &mut found,
            );
            if status == 0 { Cf::owned(found) } else { None }
        };
        if let Some(units) = units.and_then(|text| text.utf16()) {
            return Some(units);
        }
        let all = self.get("AXValue")?.utf16()?;
        let end = (end as usize).min(all.len());
        all.get(start as usize..end).map(<[u16]>::to_vec)
    }
}

/// Text cut at a fixed length can lose half of an emoji at either end.
fn whole_characters(units: &[u16]) -> String {
    let mut units = units;
    if units
        .first()
        .is_some_and(|unit| (0xdc00..0xe000).contains(unit))
    {
        units = &units[1..];
    }
    if units
        .last()
        .is_some_and(|unit| (0xd800..0xdc00).contains(unit))
    {
        units = &units[..units.len() - 1];
    }
    String::from_utf16_lossy(units)
}

/// The shared app rules know apps by their Windows program names.
fn shared_name(app: &str) -> String {
    match app {
        "Microsoft Outlook" | "Mail" => "outlook",
        "Microsoft Teams" => "teams",
        "Microsoft Word" | "Pages" => "winword",
        "Notes" | "TextEdit" => "notepad",
        "Visual Studio Code" => "code",
        "Messages" => "whatsapp",
        "\u{200e}WhatsApp" => "whatsapp",
        other => other,
    }
    .to_owned()
}

struct Job {
    method: String,
    args: Value,
    response: SyncSender<Result<Value, String>>,
    cancelled: Arc<AtomicBool>,
    deadline: Instant,
}

#[derive(Clone)]
pub struct Targeter {
    jobs: SyncSender<Job>,
}

impl Targeter {
    pub fn new() -> Result<Self, String> {
        let (jobs, incoming) = mpsc::sync_channel::<Job>(16);
        std::thread::Builder::new()
            .name("herro-targeting".into())
            .spawn(move || {
                let mut worker = Worker {
                    spell: SpellChecker::new("en-US"),
                    woken: HashSet::new(),
                    chosen: None,
                };
                loop {
                    let job = match incoming.recv_timeout(Duration::from_secs(2)) {
                        Ok(job) => job,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            objc2::rc::autoreleasepool(|_| worker.wake_browsers());
                            continue;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    let live = Live {
                        cancelled: &job.cancelled,
                        deadline: job.deadline,
                    };
                    let result = if live.yes() {
                        objc2::rc::autoreleasepool(|_| {
                            worker.dispatch(&job.method, &job.args, &live)
                        })
                    } else {
                        Err("targeting request expired or cancelled".into())
                    };
                    let _ = job.response.send(result);
                }
            })
            .map_err(|e| format!("start targeting owner thread: {e}"))?;
        Ok(Self { jobs })
    }

    pub fn dispatch(&self, method: &str, args: &Value) -> Result<Value, String> {
        self.dispatch_with_cancel(method, args, Arc::new(AtomicBool::new(false)))
    }

    /// Cancelling does not stop a question already sent to another app, but it
    /// takes away permission for every later focus, click and selection.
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
        wait.recv_timeout(timeout).unwrap_or_else(|error| {
            cancelled.store(true, Ordering::Release);
            Err(format!("targeting {method} timed out or stopped: {error}"))
        })
    }
}

struct Live<'a> {
    cancelled: &'a AtomicBool,
    deadline: Instant,
}

impl Live<'_> {
    fn yes(&self) -> bool {
        !self.cancelled.load(Ordering::Acquire) && Instant::now() < self.deadline
    }
}

struct Worker {
    spell: Option<SpellChecker>,
    /// Apps already asked to switch their accessibility support on.
    woken: HashSet<i32>,
    /// The field `resolve` picked last, so `activate` need not search for it.
    chosen: Option<(Field, Element)>,
}

impl Worker {
    fn dispatch(&mut self, method: &str, args: &Value, live: &Live) -> Result<Value, String> {
        let target = || args.get("target").unwrap_or(args);
        let snapshot = || args.get("snapshot").unwrap_or(args);
        let number = |key: &str| args.get(key).and_then(Value::as_i64).unwrap_or(0) as i32;
        match method {
            "identity" => Ok(self.identity()),
            "target_matches" => self.target_matches(target()).map(Value::Bool),
            "resolve" => Ok(self.resolve(number("x"), number("y"), live)),
            "activate" => self.activate(target(), live).map(Value::String),
            "writing_context" => Ok(self.writing_context(args.get("target"), flag(args, "richer"))),
            "correction_context" => Ok(self.correction_context(args.get("target"))),
            "prepare" => {
                let text = string(args, "text");
                let context = self.read_context(300, 80, 1000, false);
                let first = text
                    .chars()
                    .take_while(char::is_ascii_alphabetic)
                    .collect::<String>()
                    .to_lowercase();
                let ordinary = if self.is_word(&first) {
                    vec![first]
                } else {
                    Vec::new()
                };
                Ok(Value::String(herro_core::context::fit(
                    text,
                    context.as_ref(),
                    args.get("trailing_space")
                        .and_then(Value::as_bool)
                        .unwrap_or(true),
                    &strings(&args["keep"]),
                    &ordinary,
                )))
            }
            "ordinary_words" => Ok(json!(
                strings(&args["words"])
                    .into_iter()
                    .filter(|word| !word.is_empty()
                        && word
                            .split_whitespace()
                            .all(|part| self.is_word(&part.to_lowercase())))
                    .collect::<Vec<_>>()
            )),
            "selection_matches" => Ok(json!(self.selection_matches(snapshot()))),
            "select_recent" => Ok(json!(self.select_recent(
                snapshot(),
                string(args, "text"),
                live
            ))),
            _ => Err(format!("unknown targeting method {method}")),
        }
    }

    fn is_word(&mut self, word: &str) -> bool {
        self.spell.as_mut().is_some_and(|spell| spell.is_word(word))
    }

    fn focused(&mut self) -> Option<Element> {
        let pid = front_pid()?;
        if own(pid) || !trusted() {
            return None;
        }
        let app = Element::app(pid)?;
        if let Some(element) = app.element("AXFocusedUIElement") {
            return Some(element);
        }
        // Slack, VS Code and other Electron apps stay silent until asked.
        if self.woken.insert(pid) && app.set("AXManualAccessibility", &Cf::yes()) {
            std::thread::sleep(Duration::from_millis(80));
            return app.element("AXFocusedUIElement");
        }
        None
    }

    /// Which window and field are active. Reads no text and no names.
    fn identity(&mut self) -> Value {
        let focused = self.focused();
        json!({
            "hwnd": foreground_window(),
            "focus_id": focused.as_ref().map(Element::identity).unwrap_or_default(),
            "protected": focused.as_ref().is_some_and(Element::protected),
            "app": foreground_app(),
        })
    }

    fn target_matches(&mut self, target: &Value) -> Result<bool, String> {
        let window = target["hwnd"].as_u64().unwrap_or(0);
        if window == 0 || foreground_window() != window {
            return Ok(false);
        }
        let field: Option<Field> = serde_json::from_value(target["text_field"].clone())
            .map_err(|error| format!("invalid target field snapshot: {error}"))?;
        let Some(focused) = self.focused() else {
            return Ok(field.is_none());
        };
        Ok(!focused.protected() && field.is_none_or(|field| self.is_in(&focused, &field)))
    }

    /// Chrome describes its pages only after an app asks for it, and then takes
    /// two seconds. Ask every browser once, before the user wants to dictate.
    fn wake_browsers(&mut self) {
        if !trusted() {
            return;
        }
        for window in ffi::windows() {
            if window.layer == 0
                && !own(window.pid)
                && !self.woken.contains(&window.pid)
                && is_browser(window.pid)
                && let Some(app) = Element::app(window.pid)
            {
                self.woken.insert(window.pid);
                // Chrome obeys, but answers that it does not know the name.
                app.set("AXEnhancedUserInterface", &Cf::yes());
            }
        }
    }

    /// Editable fields that show in one window. Large web pages are searched
    /// only for a moment, so a dictation never waits on them. A pointer on a web
    /// page means that page, so the address bar does not count then.
    fn find_fields(
        &self,
        window: &Window,
        (x, y): (i32, i32),
        live: &Live,
    ) -> Vec<(Field, Element)> {
        let until = live
            .deadline
            .min(Instant::now() + Duration::from_millis(400));
        let (mut outside, mut on_page) = (Vec::new(), Vec::new());
        let Some(root) = window_element(window) else {
            return outside;
        };
        let mut pending = std::collections::VecDeque::from([(root, false)]);
        let (mut seen, mut pointing_at_page) = (0, false);
        while let Some((element, in_page)) = pending.pop_front() {
            seen += 1;
            if seen > 4096 || Instant::now() >= until || !live.yes() {
                break;
            }
            let Some(role) = element.text("AXRole") else {
                continue;
            };
            if let Some(field) = element.field_as(&role) {
                if visible(field.rect, window).is_some() && !element.protected() {
                    let list = if in_page { &mut on_page } else { &mut outside };
                    list.push((field, element));
                }
                continue;
            }
            let page = role == "AXWebArea";
            if page && !in_page {
                pointing_at_page |= element
                    .rect()
                    .is_some_and(|rect| distance(rect, x, y) == 0.0);
            }
            let inside = in_page || page;
            pending.extend(
                element
                    .children(256)
                    .into_iter()
                    .map(|child| (child, inside)),
            );
        }
        if !pointing_at_page {
            on_page.append(&mut outside);
        }
        on_page
    }

    /// Pick the field nearest to a point, and say how many there were.
    fn choose(&mut self, window: &Window, x: i32, y: i32, live: &Live) -> (Option<Field>, usize) {
        let mut found = self.find_fields(window, (x, y), live);
        if found.is_empty() && !own(window.pid) {
            // Slack, Claude and other Electron apps answer after the first
            // question. Ask, and look again while the user is still talking.
            let first = self.woken.insert(window.pid);
            if first && let Some(app) = Element::app(window.pid) {
                app.set("AXManualAccessibility", &Cf::yes());
            }
            let _ = element_at(window.pid, x, y);
            for _ in 0..if first { 4 } else { 1 } {
                std::thread::sleep(Duration::from_millis(80));
                found = self.find_fields(window, (x, y), live);
                if !found.is_empty() || !live.yes() {
                    break;
                }
            }
        }
        let fields: Vec<Field> = found.iter().map(|(field, _)| field.clone()).collect();
        let best = nearest(&fields, x, y);
        self.chosen = found
            .into_iter()
            .find(|(field, _)| Some(field) == best.as_ref());
        (best, fields.len())
    }

    fn resolve(&mut self, x: i32, y: i32, live: &Live) -> Value {
        let display = ffi::display_at(f64::from(x), f64::from(y));
        let foreground = foreground_window();
        let windows: Vec<Window> = ffi::windows()
            .into_iter()
            .filter(|window| {
                // Herro's own window is a target only while the user is in it.
                (!own(window.pid) || window.id == foreground)
                    && window.layer == 0
                    && window.rect.size.width > 40.0
                    && window.rect.size.height > 40.0
            })
            .collect();
        let here = |window: &Window| {
            let rect = window.rect;
            ffi::display_at(
                rect.origin.x + rect.size.width / 2.0,
                rect.origin.y + rect.size.height / 2.0,
            ) == display
        };
        let focused = self.focused();
        let identity = focused.as_ref().map(Element::identity).unwrap_or_default();
        let active = windows.iter().find(|window| window.id == foreground);
        if foreground != 0
            && active.is_none_or(here)
            && focused
                .as_ref()
                .is_some_and(|field| field.field().is_some())
        {
            return json!({"hwnd":foreground,"app":foreground_app(),"reason":"focused field","keep_focus":true,"text_field":null,"focus_id":identity,"point":[x,y]});
        }
        let Some(window) = windows
            .iter()
            .find(|window| window.rect.contains(f64::from(x), f64::from(y)))
            .or_else(|| active.filter(|window| here(window)))
            .or_else(|| windows.iter().find(|window| here(window)))
        else {
            return Value::Null;
        };
        let (field, count) = self.choose(window, x, y, live);
        if field.is_none() && window.id == foreground {
            return Value::Null;
        }
        let reason = if field.is_some() {
            format!("nearest of {count} fields")
        } else {
            "window only".to_owned()
        };
        json!({"hwnd":window.id,"app":app_name(window.pid),"reason":reason,"keep_focus":false,"text_field":field,"focus_id":identity,"point":[x,y]})
    }

    fn read_context(
        &mut self,
        before: isize,
        after: isize,
        selected: isize,
        single: bool,
    ) -> Option<Value> {
        let element = self.focused()?;
        element.field()?;
        if element.protected() {
            return None;
        }
        if single
            && element
                .get("AXSelectedTextRanges")
                .is_some_and(|ranges| ranges.items(2).len() > 1)
        {
            return None;
        }
        let range: CFRange = element.value("AXSelectedTextRange", ffi::AX_RANGE)?;
        let start = range.location.max(0);
        let end = start + range.length.max(0);
        let total = element
            .get("AXNumberOfCharacters")
            .and_then(|count| count.number())
            .map(|count| count as isize)
            .or_else(|| Some(element.get("AXValue")?.utf16()?.len() as isize))?;
        let read =
            |from: isize, to: isize| Some(whole_characters(&element.text_in(from, to.min(total))?));
        Some(json!({
            "before": read((start - before).max(0), start)?,
            "after": read(end, end + after)?,
            "selected": read(start, end.min(start + selected))?,
        }))
    }

    /// The whole text of one field, used to notice a correction the user types.
    fn correction_context(&mut self, target: Option<&Value>) -> Value {
        let window = foreground_window();
        let mut result = json!({"hwnd":window,"focus_id":[],"app":foreground_app(),
            "protected":false,"text_available":false,"field_text":""});
        let target = target.filter(|target| !target.is_null());
        if target.is_some_and(|target| target["hwnd"].as_u64() != Some(window)) {
            return result;
        }
        let Some(element) = self.focused() else {
            return result;
        };
        if element.protected() {
            result["protected"] = json!(true);
            return result;
        }
        if element.field().is_none() {
            return result;
        }
        result["focus_id"] = json!(element.identity());
        if target.is_some_and(|target| {
            target["focus_id"].is_array() && target["focus_id"] != result["focus_id"]
        }) {
            return result;
        }
        if element
            .get("AXNumberOfCharacters")
            .and_then(|count| count.number())
            .is_some_and(|count| count > 24_000)
        {
            return result;
        }
        if let Some(text) = element.text("AXValue")
            && text.chars().count() <= 12_000
        {
            result["field_text"] = json!(text);
            result["text_available"] = json!(true);
        }
        result
    }

    fn writing_context(&mut self, target: Option<&Value>, richer: bool) -> Value {
        let window = foreground_window();
        let app = foreground_app();
        let mut result = json!({"before":"","after":"","selected":"","app":app,"title":"",
            "hwnd":window,"focus_id":[],"protected":false,"site":"","category":"other","visible":""});
        if let Some(target) = target.filter(|target| !target.is_null())
            && target["hwnd"].as_u64() != Some(window)
        {
            result["app"] = target["app"].clone();
            result["hwnd"] = json!(0);
            return result;
        }
        let Some(focused) = self.focused() else {
            return result;
        };
        result["focus_id"] = json!(focused.identity());
        if focused.protected() {
            result["protected"] = json!(true);
            return result;
        }
        if let Some(context) = self.read_context(1600, 600, 12001, true) {
            for key in ["before", "after", "selected"] {
                result[key] = context[key].clone();
            }
        }
        let title = focused
            .element("AXWindow")
            .and_then(|window| window.text("AXTitle"))
            .unwrap_or_default();
        let (address, visible) = if richer {
            nearby(&focused)
        } else {
            Default::default()
        };
        let (site, category) =
            herro_core::app_context::classify(&shared_name(&app), &title, &address);
        result["title"] = json!(title);
        result["site"] = json!(site);
        result["category"] = json!(category);
        result["visible"] = json!(visible);
        result
    }

    /// True while the window, field and surrounding text are all unchanged.
    fn unchanged(&mut self, snapshot: &Value) -> Option<(Element, Value)> {
        if flag(snapshot, "protected") || snapshot["hwnd"].as_u64() != Some(foreground_window()) {
            return None;
        }
        let focused = self.focused()?;
        if json!(focused.identity()) != snapshot["focus_id"] {
            return None;
        }
        let context = self.read_context(1600, 600, 12001, true)?;
        (context["before"] == snapshot["before"] && context["after"] == snapshot["after"])
            .then_some((focused, context))
    }

    fn selection_matches(&mut self, snapshot: &Value) -> bool {
        !string(snapshot, "selected").is_empty()
            && self
                .unchanged(snapshot)
                .is_some_and(|(_, context)| context["selected"] == snapshot["selected"])
    }

    /// Select text Herro just inserted, but only if it is still right there.
    fn select_recent(&mut self, snapshot: &Value, text: &str, live: &Live) -> bool {
        let Some((focused, context)) = self.unchanged(snapshot) else {
            return false;
        };
        if text.is_empty()
            || !string(&context, "selected").is_empty()
            || !string(&context, "before").ends_with(text)
        {
            return false;
        }
        let Some(caret) = focused.value::<CFRange>("AXSelectedTextRange", ffi::AX_RANGE) else {
            return false;
        };
        let length = text.encode_utf16().count() as isize;
        let range = CFRange {
            location: caret.location - length,
            length,
        };
        if range.location < 0
            || focused
                .text_in(range.location, caret.location)
                .is_none_or(|units| String::from_utf16_lossy(&units) != text)
            || !live.yes()
        {
            return false;
        }
        // SAFETY: the range is copied into a new value that Cf owns.
        let value =
            unsafe { Cf::owned(ffi::AXValueCreate(ffi::AX_RANGE, (&raw const range).cast())) };
        value.is_some_and(|value| focused.set("AXSelectedTextRange", &value))
            && focused.value::<CFRange>("AXSelectedTextRange", ffi::AX_RANGE) == Some(range)
    }

    fn activate(&mut self, target: &Value, live: &Live) -> Result<String, String> {
        if flag(target, "keep_focus") || !live.yes() {
            return Ok(String::new());
        }
        // The user moved to another field after the target was chosen.
        if self.focused().is_some_and(|element| {
            json!(element.identity()) != target["focus_id"] && element.field().is_some()
        }) {
            return Ok(String::new());
        }
        let id = target["hwnd"].as_u64().unwrap_or(0);
        let Some(window) = ffi::windows().into_iter().find(|window| window.id == id) else {
            return Ok(String::new());
        };
        if own(window.pid) {
            return Ok(String::new());
        }
        let mut moved = String::new();
        if foreground_window() != id {
            if !live.yes() {
                return Ok(moved);
            }
            if let Some(element) = window_element(&window) {
                element.perform("AXRaise");
            }
            if let Some(app) = Element::app(window.pid) {
                app.set("AXFrontmost", &Cf::yes());
            }
            let until = live
                .deadline
                .min(Instant::now() + Duration::from_millis(400));
            while foreground_window() != id {
                if Instant::now() >= until || !live.yes() {
                    return Ok(moved);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            moved = "window".into();
        }
        let mut field: Option<Field> = serde_json::from_value(target["text_field"].clone()).ok();
        if field.is_none() && moved == "window" {
            if self
                .focused()
                .is_some_and(|element| element.field().is_some())
            {
                return Ok(moved);
            }
            let point = |index: usize| target["point"][index].as_i64().unwrap_or(0) as i32;
            field = self.choose(&window, point(0), point(1), live).0;
        }
        let Some(field) = field else {
            return Ok(moved);
        };
        if self.field_has_focus(&field) || !live.yes() {
            return Ok(moved);
        }
        let chosen = self
            .chosen
            .as_ref()
            .filter(|(known, _)| *known == field)
            .map(|(_, element)| element.clone())
            .or_else(|| {
                let (x, y) = field.center();
                element_at(window.pid, x, y)
            });
        let Some(element) = chosen else {
            return Ok(moved);
        };
        element.set("AXFocused", &Cf::yes());
        if !self.gets_focus(&field, live) {
            // Some controls take the focus only from a click. The page may
            // have moved since, so ask where the field is now.
            let Some((x, y)) = element
                .rect()
                .and_then(|rect| visible(rect, &window))
                .filter(|(x, y)| live.yes() && shows_at(&element, *x, *y))
            else {
                return Ok(moved);
            };
            click(x, y)?;
            if !self.gets_focus(&field, live) {
                return Ok(moved);
            }
        }
        Ok("field".into())
    }

    /// Wait a moment for the focus to arrive. Web pages take their time.
    fn gets_focus(&mut self, field: &Field, live: &Live) -> bool {
        let until = live
            .deadline
            .min(Instant::now() + Duration::from_millis(250));
        loop {
            std::thread::sleep(Duration::from_millis(15));
            if self.field_has_focus(field) {
                return true;
            }
            if Instant::now() >= until || !live.yes() {
                return false;
            }
        }
    }

    fn field_has_focus(&mut self, field: &Field) -> bool {
        self.focused()
            .is_some_and(|element| self.is_in(&element, field))
    }

    /// Whether this is the chosen field. It counts even if the page moved it.
    fn is_in(&self, focused: &Element, field: &Field) -> bool {
        self.chosen
            .as_ref()
            .is_some_and(|(known, element)| known == field && element == focused)
            || has_focus(focused, field)
    }
}

fn has_focus(focused: &Element, field: &Field) -> bool {
    let [left, top, width, height] = field.rect;
    focused.rect().is_some_and(|[x, y, w, h]| {
        w > 0 && h > 0 && left <= x && top <= y && x + w <= left + width && y + h <= top + height
    })
}

/// The middle of the part of a rectangle that is inside the window. A page can
/// hold fields that are scrolled out of view.
fn visible(rect: [i32; 4], window: &Window) -> Option<(i32, i32)> {
    let [x, y, w, h] = rect;
    let (at, size) = (window.rect.origin, window.rect.size);
    let (left, top) = (x.max(at.x as i32), y.max(at.y as i32));
    let right = (x + w).min((at.x + size.width) as i32);
    let bottom = (y + h).min((at.y + size.height) as i32);
    (right - left >= 4 && bottom - top >= 4).then_some(((left + right) / 2, (top + bottom) / 2))
}

/// True if a click at this point would reach the control. The window list cannot
/// tell: the Dock and Notification Center own clear windows over the whole screen.
fn shows_at(element: &Element, x: i32, y: i32) -> bool {
    // SAFETY: returns a new reference that this value owns.
    let Some(everything) = (unsafe { Cf::owned(ffi::AXUIElementCreateSystemWide()) }) else {
        return false;
    };
    // SAFETY: the element is valid. A frozen app must not freeze Herro.
    unsafe { ffi::AXUIElementSetMessagingTimeout(everything.raw(), 0.4) };
    let mut hit = at(&Element(everything), x, y);
    for _ in 0..12 {
        let Some(here) = hit else { return false };
        if here == *element {
            return true;
        }
        hit = here.element("AXParent");
    }
    false
}

fn window_element(window: &Window) -> Option<Element> {
    if !trusted() || own(window.pid) {
        return None;
    }
    Element::app(window.pid)?
        .get("AXWindows")?
        .items(64)
        .into_iter()
        .map(Element)
        .find(|element| element.window_id() == Some(window.id))
}

fn element_at(pid: i32, x: i32, y: i32) -> Option<Element> {
    at(&Element::app(pid)?, x, y)
}

fn at(place: &Element, x: i32, y: i32) -> Option<Element> {
    let mut found = std::ptr::null();
    // SAFETY: on success `found` holds a new reference, which Cf owns.
    unsafe {
        let status =
            ffi::AXUIElementCopyElementAtPosition(place.0.raw(), x as f32, y as f32, &mut found);
        if status == 0 { Cf::owned(found) } else { None }
    }
    .map(Element)
}

/// The web address and the labels around the field, within tight limits.
fn nearby(focused: &Element) -> (String, String) {
    let deadline = Instant::now() + Duration::from_millis(200);
    let mut address = String::new();
    let mut neighborhood = focused.clone();
    let mut parent = focused.clone();
    for depth in 0..40 {
        if Instant::now() >= deadline {
            break;
        }
        let Some(next) = parent.element("AXParent") else {
            break;
        };
        let role = next.text("AXRole").unwrap_or_default();
        if role == "AXWebArea" {
            address = next
                .text("AXURL")
                .map(|url| safe_address(&url).chars().take(240).collect())
                .unwrap_or_default();
            break;
        }
        if matches!(role.as_str(), "AXWindow" | "AXApplication") {
            break;
        }
        if depth < 6 {
            neighborhood = next.clone();
        }
        parent = next;
    }
    let mut pieces: Vec<String> = Vec::new();
    let mut pending = vec![(neighborhood, 0)];
    let (mut count, mut characters) = (0, 0);
    while let Some((node, depth)) = pending.pop() {
        if count >= 70 || characters >= 1800 || Instant::now() >= deadline {
            break;
        }
        count += 1;
        // The field's own text is already in the context around the caret.
        if node == *focused || node.protected() {
            continue;
        }
        let label = match node.text("AXRole").as_deref() {
            Some("AXStaticText") => node.text("AXValue"),
            Some("AXLink") => node.text("AXTitle"),
            _ => None,
        };
        if let Some(label) = label.filter(|label| !label.trim().is_empty()) {
            let piece: String = label.chars().take(180).collect();
            characters += piece.chars().count();
            if !pieces.contains(&piece) {
                pieces.push(piece);
            }
        }
        if depth < 6 {
            pending.extend(
                node.children(16)
                    .into_iter()
                    .rev()
                    .map(|child| (child, depth + 1)),
            );
        }
    }
    (address, pieces.join("\n").chars().take(1800).collect())
}

/// Host and path only. Sign-in details, ports and queries are dropped.
fn safe_address(value: &str) -> String {
    let value = value.split_once("://").map_or(value, |(_, tail)| tail);
    let value = value.split(['?', '#']).next().unwrap_or("");
    let (host, path) = value.split_once('/').unwrap_or((value, ""));
    let host = host.rsplit('@').next().unwrap_or("");
    let host = host.split(':').next().unwrap_or("");
    if host.is_empty() || path.is_empty() {
        host.to_owned()
    } else {
        format!("{host}/{path}")
    }
}

/// One click, with the pointer put back where it was.
fn click(x: i32, y: i32) -> Result<(), String> {
    let back = cursor_pos()?;
    let send = |kind: u32, x: i32, y: i32| {
        let point = CGPoint {
            x: f64::from(x),
            y: f64::from(y),
        };
        // SAFETY: a null source is allowed, and Cf releases the event.
        unsafe {
            if let Some(event) = Cf::owned(ffi::CGEventCreateMouseEvent(
                std::ptr::null(),
                kind,
                point,
                0,
            )) {
                ffi::CGEventSetIntegerValueField(event.raw(), ffi::EVENT_USER_DATA, ffi::OWN_INPUT);
                ffi::CGEventPost(0, event.raw());
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    send(1, x, y);
    send(2, x, y);
    send(5, back.0, back.1);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_closest_field_wins_and_a_smaller_field_breaks_a_tie() {
        let field = |rect| Field { rect };
        let fields = [
            field([0, 0, 500, 500]),
            field([10, 10, 50, 20]),
            field([600, 0, 50, 20]),
        ];
        assert_eq!(nearest(&fields, 20, 20), Some(fields[1].clone()));
        assert_eq!(nearest(&fields, 610, 5), Some(fields[2].clone()));
        assert_eq!(nearest(&[], 0, 0), None);
        assert_eq!(distance([0, 0, 10, 10], 13, 14), 5.0);
    }

    #[test]
    fn only_the_part_of_a_field_inside_the_window_counts() {
        let window = Window {
            rect: ffi::CGRect {
                origin: CGPoint { x: 100.0, y: 100.0 },
                size: CGSize {
                    width: 200.0,
                    height: 100.0,
                },
            },
            id: 1,
            pid: 1,
            layer: 0,
        };
        assert_eq!(visible([110, 110, 20, 20], &window), Some((120, 120)));
        assert_eq!(visible([110, 180, 20, 200], &window), Some((120, 190)));
        assert_eq!(visible([110, 400, 20, 20], &window), None);
    }

    #[test]
    fn only_writable_text_controls_are_fields() {
        let rect = [0, 0, 100, 20];
        assert!(is_editable("AXTextArea", true, true, rect));
        assert!(!is_editable("AXTextArea", true, false, rect));
        assert!(!is_editable("AXTextField", false, true, rect));
        assert!(!is_editable("AXButton", true, true, rect));
        assert!(!is_editable("AXTextField", true, true, [0, 0, 3, 20]));
    }

    #[test]
    fn addresses_lose_private_parts_and_cut_emoji_are_dropped() {
        assert_eq!(
            safe_address("https://me:pw@Mail.example.com:443/a/b?token=1#x"),
            "Mail.example.com/a/b"
        );
        assert_eq!(safe_address("https://example.com"), "example.com");
        let units: Vec<u16> = "👋hi👋".encode_utf16().collect();
        assert_eq!(whole_characters(&units[1..units.len() - 1]), "hi");
    }

    #[test]
    fn requests_are_answered_and_cancelled_requests_are_refused() {
        let targeter = Targeter::new().unwrap();
        assert!(targeter.dispatch("nonsense", &json!({})).is_err());
        let cancelled = Arc::new(AtomicBool::new(true));
        assert!(
            targeter
                .dispatch_with_cancel("identity", &json!({}), cancelled)
                .is_err()
        );
        let words = targeter
            .dispatch(
                "ordinary_words",
                &json!({"words":["keyboard","Zxqvharrow"]}),
            )
            .unwrap();
        assert_eq!(words, json!(["keyboard"]));
    }
}
