//! Watches the keyboard for the dictation shortcut.
//!
//! This runs as a second copy of Herro (`Herro --keys`), so a problem here can
//! never take the app down. It keeps the shortcut itself away from other apps,
//! as on Windows: a mouse side button that reached them would undo the user's
//! highlight before the dictation could replace it. It changes no other key. It
//! speaks the same JSON lines as the Windows helper, and it stores Windows key
//! numbers so both computers share one settings format and one set of rules.
use super::ffi::{self, CFTypeRef, Cf};
use herro_core::hotkey::{HandleResult, HookEvent, Hotkey, HotkeyState};
use serde_json::{Value, json};
use std::ffi::c_void;
use std::io::{BufRead, Read, Write};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const DOWN: u32 = 0x100;
const UP: u32 = 0x101;
const MAX_COMMAND: u64 = 65_536;

/// Mac key number, then the Windows key number.
const KEYS: &[(u16, u16)] = &[
    (0, 0x41),
    (11, 0x42),
    (8, 0x43),
    (2, 0x44),
    (14, 0x45),
    (3, 0x46),
    (5, 0x47),
    (4, 0x48),
    (34, 0x49),
    (38, 0x4a),
    (40, 0x4b),
    (37, 0x4c),
    (46, 0x4d),
    (45, 0x4e),
    (31, 0x4f),
    (35, 0x50),
    (12, 0x51),
    (15, 0x52),
    (1, 0x53),
    (17, 0x54),
    (32, 0x55),
    (9, 0x56),
    (13, 0x57),
    (7, 0x58),
    (16, 0x59),
    (6, 0x5a),
    (29, 0x30),
    (18, 0x31),
    (19, 0x32),
    (20, 0x33),
    (21, 0x34),
    (23, 0x35),
    (22, 0x36),
    (26, 0x37),
    (28, 0x38),
    (25, 0x39),
    (51, 0x08),
    (48, 0x09),
    (36, 0x0d),
    (76, 0x0d),
    (53, 0x1b),
    (49, 0x20),
    (116, 0x21),
    (121, 0x22),
    (119, 0x23),
    (115, 0x24),
    (123, 0x25),
    (126, 0x26),
    (124, 0x27),
    (125, 0x28),
    (114, 0x2d),
    (117, 0x2e),
    (82, 0x60),
    (83, 0x61),
    (84, 0x62),
    (85, 0x63),
    (86, 0x64),
    (87, 0x65),
    (88, 0x66),
    (89, 0x67),
    (91, 0x68),
    (92, 0x69),
    (67, 0x6a),
    (69, 0x6b),
    (78, 0x6d),
    (65, 0x6e),
    (75, 0x6f),
    (122, 0x70),
    (120, 0x71),
    (99, 0x72),
    (118, 0x73),
    (96, 0x74),
    (97, 0x75),
    (98, 0x76),
    (100, 0x77),
    (101, 0x78),
    (109, 0x79),
    (103, 0x7a),
    (111, 0x7b),
    (105, 0x7c),
    (107, 0x7d),
    (113, 0x7e),
    (106, 0x7f),
    (64, 0x80),
    (79, 0x81),
    (80, 0x82),
    (90, 0x83),
    (41, 0xba),
    (24, 0xbb),
    (43, 0xbc),
    (27, 0xbd),
    (47, 0xbe),
    (44, 0xbf),
    (50, 0xc0),
    (33, 0xdb),
    (42, 0xdc),
    (30, 0xdd),
    (39, 0xde),
    (10, 0xe2),
];

/// Mac key number, Windows key number, and the flag that says it is down.
const MODIFIERS: &[(u16, u16, u64)] = &[
    (59, 0xa2, 0x1),
    (62, 0xa3, 0x2000),
    (58, 0xa4, 0x20),
    (61, 0xa5, 0x40),
    (56, 0xa0, 0x2),
    (60, 0xa1, 0x4),
    (55, 0x5b, 0x8),
    (54, 0x5c, 0x10),
];

fn windows_key(mac: u16) -> Option<u16> {
    KEYS.iter()
        .find(|(from, _)| *from == mac)
        .map(|(_, to)| *to)
}

fn physically_down(vk: u16) -> bool {
    // SAFETY: these read the current hardware state and own nothing.
    unsafe {
        if matches!(vk, 5 | 6) {
            return ffi::CGEventSourceButtonState(ffi::HID_STATE, u32::from(vk) - 2) != 0;
        }
        MODIFIERS
            .iter()
            .map(|(mac, windows, _)| (*mac, *windows))
            .chain(KEYS.iter().copied())
            .filter(|(_, windows)| *windows == vk)
            .any(|(mac, _)| ffi::CGEventSourceKeyState(ffi::HID_STATE, mac) != 0)
    }
}

/// Shortcut names as they are printed on a Mac keyboard.
pub fn label(spec: &str) -> String {
    mac_names(
        &Hotkey::parse(spec)
            .map(|hotkey| hotkey.label())
            .unwrap_or_default(),
    )
}

/// The shared shortcut rules speak of Windows keys. Use the Mac names.
pub fn mac_names(text: &str) -> String {
    text.replace("Ctrl", "Control")
        .replace("Alt", "Option")
        .replace("Win", "Command")
        .replace("Backspace", "Delete")
        .replace("Enter", "Return")
}

struct State {
    dictation: HotkeyState,
    restore: Option<HotkeyState>,
    output: SyncSender<Value>,
    started: Instant,
}

impl State {
    fn new(hotkey: Hotkey, restore: Option<Hotkey>, output: SyncSender<Value>) -> Self {
        // Nothing starts until the app says it is ready.
        let off = |hotkey| {
            let mut state = HotkeyState::new(hotkey);
            state.enabled = false;
            state
        };
        Self {
            dictation: off(hotkey),
            restore: restore.map(off),
            output,
            started: Instant::now(),
        }
    }

    fn emit(&self, value: Value) {
        // A stuck app must not hold up the keyboard. Stopping here makes the
        // app cancel the recording and start a fresh helper.
        if self.output.try_send(value).is_err() {
            std::process::exit(1);
        }
    }

    /// True when the press belongs to a shortcut and no other app may see it.
    fn key(&mut self, message: u32, vk: u16) -> bool {
        let now = self.started.elapsed().as_secs_f64();
        let capturing = self.dictation.is_capturing();
        if message == DOWN && !capturing {
            self.dictation.prune(vk, physically_down);
            if let Some(restore) = &mut self.restore {
                restore.prune(vk, physically_down);
            }
        }
        let HandleResult {
            events,
            mut suppress,
            ..
        } = self.dictation.handle(message, vk, 0, now);
        for event in events {
            self.emit(event_json(event));
        }
        if !capturing && let Some(restore) = &mut self.restore {
            let result = restore.handle(message, vk, 0, now);
            suppress |= result.suppress;
            if result.events.contains(&HookEvent::Start) {
                self.emit(json!({"ev":"action","action":"restore"}));
            }
        }
        suppress
    }

    /// macOS can hide a key release, for example while the screen locks.
    /// Without this check a recording could then run on.
    fn release_missed_keys(&mut self) {
        let now = self.started.elapsed().as_secs_f64();
        let missed: Vec<u16> = self
            .dictation
            .last_event
            .iter()
            .filter(|(vk, (down, at))| *down && now - at > 0.3 && !physically_down(**vk))
            .map(|(vk, _)| *vk)
            .collect();
        for vk in missed {
            self.key(UP, vk);
        }
    }

    fn command(&mut self, value: &Value) -> Result<bool, String> {
        let spec = value["spec"]
            .as_str()
            .or(value["hotkey"].as_str())
            .unwrap_or("");
        match value["cmd"].as_str().unwrap_or("") {
            "set" | "hotkey" => self.dictation.set_hotkey(Hotkey::parse(spec)?),
            "restore" => {
                let enabled = self
                    .restore
                    .as_ref()
                    .map_or(self.dictation.enabled, |restore| restore.enabled);
                self.restore = if spec.is_empty() {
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
                if value["target"].as_str() != Some("restore") {
                    self.dictation.enabled = enabled;
                    if !enabled {
                        self.dictation.reset();
                    }
                }
                if let Some(restore) = &mut self.restore {
                    restore.enabled = enabled;
                    restore.reset();
                }
            }
            "reset" => {
                self.dictation.reset();
                if let Some(restore) = &mut self.restore {
                    restore.reset();
                }
            }
            "capture" => {
                self.dictation.capture();
                if let Some(restore) = &mut self.restore {
                    restore.reset();
                }
            }
            "cancel_capture" => self.dictation.cancel_capture(),
            "quit" => return Ok(false),
            name => return Err(format!("unknown hook command {name:?}")),
        }
        Ok(true)
    }
}

fn event_json(event: HookEvent) -> Value {
    match event {
        HookEvent::Start => json!({"ev":"start"}),
        HookEvent::Stop => json!({"ev":"stop"}),
        HookEvent::Cancel { quiet } => json!({"ev":"cancel","quiet":quiet}),
        HookEvent::Lock => json!({"ev":"lock"}),
        HookEvent::Held { value } => json!({"ev":"held","value":value}),
        HookEvent::Capture { keys, done } => json!({"ev":"capture","keys":keys,"done":done}),
    }
}

/// What the event listener needs. It lives until the helper exits.
struct Listener {
    state: Arc<Mutex<State>>,
    tap: AtomicPtr<c_void>,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|error| error.into_inner())
}

/// Turn one macOS event into a key press or release, if it is one.
fn translate(kind: u32, flags: u64, code: i64, button: i64) -> Option<(u32, u16)> {
    match kind {
        10 => Some((DOWN, windows_key(code as u16)?)),
        11 => Some((UP, windows_key(code as u16)?)),
        12 => {
            let (_, vk, bit) = MODIFIERS.iter().find(|(mac, ..)| i64::from(*mac) == code)?;
            Some((if flags & bit != 0 { DOWN } else { UP }, *vk))
        }
        // The two side buttons on a mouse.
        25 | 26 if matches!(button, 3 | 4) => {
            Some((if kind == 25 { DOWN } else { UP }, button as u16 + 2))
        }
        _ => None,
    }
}

unsafe extern "C" fn on_event(
    _proxy: *mut c_void,
    kind: u32,
    event: CFTypeRef,
    user: *mut c_void,
) -> CFTypeRef {
    // SAFETY: `user` is the leaked Listener passed when the tap was made, and
    // macOS lends a valid event for the length of this call.
    unsafe {
        let listener = &*user.cast::<Listener>();
        if kind >= 0xffff_fffe {
            // macOS switched the listener off, for example after a long pause.
            ffi::CGEventTapEnable(listener.tap.load(Ordering::Acquire), 1);
            return event;
        }
        if ffi::CGEventGetIntegerValueField(event, ffi::EVENT_USER_DATA) != ffi::OWN_INPUT
            && let Some((message, vk)) = translate(
                kind,
                ffi::CGEventGetFlags(event),
                ffi::CGEventGetIntegerValueField(event, 9),
                ffi::CGEventGetIntegerValueField(event, 3),
            )
        {
            let ours = lock(&listener.state).key(message, vk);
            // A listener that may not block has its answer ignored by macOS.
            if ours {
                return std::ptr::null();
            }
        }
    }
    event
}

fn read_commands(state: &Mutex<State>, input: impl Read) {
    let mut reader = std::io::BufReader::new(input);
    loop {
        let mut line = Vec::new();
        let read = reader
            .by_ref()
            .take(MAX_COMMAND)
            .read_until(b'\n', &mut line);
        if !matches!(read, Ok(count) if count > 0) || line.last() != Some(&b'\n') {
            return;
        }
        let Ok(value) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let mut state = lock(state);
        match state.command(&value) {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => state.emit(json!({"ev":"error","error":error})),
        }
    }
}

/// One registration with macOS, on the run loop of this thread.
struct Tap {
    port: Cf,
    _source: Cf,
    blocks: bool,
}

impl Tap {
    fn new(listener: &'static Listener, blocks: bool) -> Option<Self> {
        let events = [10, 11, 12, 25, 26]
            .iter()
            .fold(0u64, |mask, kind| mask | 1 << kind);
        // SAFETY: the callback and its data live until the process exits. The
        // run loop belongs to this thread and keeps its own reference to the
        // source. Options: this login session, after other listeners, and
        // whether it only listens.
        unsafe {
            if ffi::CGPreflightListenEventAccess() == 0 {
                return None;
            }
            let port = Cf::owned(ffi::CGEventTapCreate(
                1,
                1,
                u32::from(!blocks),
                events,
                on_event,
                std::ptr::from_ref(listener).cast_mut().cast(),
            ))?;
            let source = Cf::owned(ffi::CFMachPortCreateRunLoopSource(
                std::ptr::null(),
                port.raw(),
                0,
            ))?;
            listener.tap.store(port.raw().cast_mut(), Ordering::Release);
            ffi::CFRunLoopAddSource(
                ffi::CFRunLoopGetCurrent(),
                source.raw(),
                ffi::kCFRunLoopCommonModes,
            );
            ffi::CGEventTapEnable(port.raw(), 1);
            Some(Self {
                port,
                _source: source,
                blocks,
            })
        }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        // SAFETY: the port is still owned here. This also ends its source.
        unsafe {
            ffi::CGEventTapEnable(self.port.raw(), 0);
            ffi::CFMachPortInvalidate(self.port.raw());
        }
    }
}

fn listen(state: Arc<Mutex<State>>) -> Result<(), String> {
    let listener: &'static Listener = Box::leak(Box::new(Listener {
        state: state.clone(),
        tap: AtomicPtr::default(),
    }));
    // Blocking needs the Accessibility permission. Listening does not.
    // SAFETY: a plain permission query.
    let may_block = || unsafe { ffi::AXIsProcessTrusted() != 0 };
    let start = |blocks: bool| {
        Tap::new(listener, blocks).or_else(|| blocks.then(|| Tap::new(listener, false)).flatten())
    };
    let mut waited = false;
    let mut tap = loop {
        if let Some(tap) = start(may_block()) {
            break tap;
        }
        if !waited {
            waited = true;
            lock(&state).emit(json!({"ev":"waiting","permission":"input_monitoring"}));
        }
        std::thread::sleep(Duration::from_secs(1));
    };
    lock(&state).emit(json!({"ev":"ready","pid":std::process::id(),"protocol":1,"enabled":false}));
    let mut allowed = may_block();
    loop {
        // SAFETY: runs this thread's own loop. Events are handled meanwhile.
        unsafe { ffi::CFRunLoopRunInMode(ffi::kCFRunLoopDefaultMode, 0.5, 0) };
        lock(&state).release_missed_keys();
        // Follow the permission. A blocking listener that lost it could hold up
        // every key and click on the Mac, so never keep one.
        if may_block() != allowed {
            allowed = !allowed;
            if tap.blocks != allowed {
                drop(tap);
                tap = start(allowed).ok_or("macOS ended the keyboard listener")?;
            }
        }
    }
}

/// The whole helper. It exits when the app closes the pipe or quits.
pub fn run(arguments: &[String]) -> Result<(), String> {
    let value = |name: &str| {
        arguments
            .windows(2)
            .find(|pair| pair[0] == name)
            .map_or("", |pair| pair[1].as_str())
    };
    let hotkey = Hotkey::parse(value("--hotkey"))?;
    let restore = match value("--restore") {
        "" => None,
        spec => Some(Hotkey::parse(spec)?),
    };
    let (output, messages) = sync_channel::<Value>(512);
    std::thread::spawn(move || {
        let mut stdout = std::io::stdout().lock();
        for message in messages {
            if writeln!(stdout, "{message}")
                .and_then(|()| stdout.flush())
                .is_err()
            {
                std::process::exit(1);
            }
        }
    });
    let state = Arc::new(Mutex::new(State::new(hotkey, restore, output)));
    let commands = state.clone();
    std::thread::spawn(move || {
        read_commands(&commands, std::io::stdin());
        std::process::exit(0);
    });
    listen(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::Receiver;

    fn state(spec: &str) -> (State, Receiver<Value>) {
        let (output, messages) = sync_channel(64);
        let mut state = State::new(Hotkey::parse(spec).unwrap(), None, output);
        state
            .command(&json!({"cmd":"enabled","value":true}))
            .unwrap();
        (state, messages)
    }

    #[test]
    fn key_tables_have_no_duplicates() {
        let mut mac: Vec<u16> = KEYS.iter().map(|key| key.0).collect();
        mac.extend(MODIFIERS.iter().map(|key| key.0));
        let total = mac.len();
        mac.sort_unstable();
        mac.dedup();
        assert_eq!(mac.len(), total);
    }

    #[test]
    fn each_side_of_a_modifier_is_its_own_key() {
        // Right Option down while Left Option is up, then the reverse.
        assert_eq!(translate(12, 0x40, 61, 0), Some((DOWN, 0xa5)));
        assert_eq!(translate(12, 0x20, 61, 0), Some((UP, 0xa5)));
        assert_eq!(translate(12, 0x20, 58, 0), Some((DOWN, 0xa4)));
        assert_eq!(translate(10, 0, 53, 0), Some((DOWN, 0x1b)));
        assert_eq!(translate(25, 0, 0, 4), Some((DOWN, 6)));
        assert_eq!(translate(25, 0, 0, 2), None);
        assert_eq!(translate(10, 0, 9999, 0), None);
    }

    #[test]
    fn only_the_shortcut_is_kept_from_other_apps() {
        let (mut state, _messages) = state("6");
        for (key, ours) in [(6, true), (5, false), (0x41, false), (0xa2, false)] {
            assert_eq!(state.key(DOWN, key), ours, "press {key}");
            assert_eq!(state.key(UP, key), ours, "release {key}");
        }
        // The restore shortcut may end in Delete, which would erase text.
        // Held modifiers are asked of the real keyboard, so use one key here.
        for command in [
            json!({"cmd":"restore","hotkey":"8"}),
            json!({"cmd":"enabled","value":true}),
        ] {
            state.command(&command).unwrap();
        }
        assert!(state.key(DOWN, 8) && state.key(UP, 8));
        assert!(!state.key(DOWN, 0x41) && !state.key(UP, 0x41));
        // A paused Herro gives the button back.
        state
            .command(&json!({"cmd":"enabled","value":false}))
            .unwrap();
        assert!(!state.key(DOWN, 6) && !state.key(UP, 6));
    }

    #[test]
    fn a_missed_release_ends_the_recording() {
        // Nobody is holding F20 while tests run, so it counts as released.
        let (mut state, messages) = state("131");
        state.key(DOWN, 131);
        let saw = |name: &str| messages.try_iter().filter(|m| m["ev"] == name).count();
        assert_eq!(saw("start"), 1);
        std::thread::sleep(Duration::from_millis(350));
        state.release_missed_keys();
        assert_eq!(saw("stop"), 1);
        state.release_missed_keys();
        assert_eq!(messages.try_iter().count(), 0);
    }

    #[test]
    fn commands_are_read_until_quit_and_bad_ones_are_reported() {
        let (state, messages) = state("165");
        let state = Mutex::new(state);
        let input = b"{\"cmd\":\"set\",\"hotkey\":\"0\"}\nnot json\n{\"cmd\":\"set\",\"hotkey\":\"120\"}\n{\"cmd\":\"quit\"}\n{\"cmd\":\"set\",\"hotkey\":\"121\"}\n";
        read_commands(&state, &input[..]);
        assert_eq!(lock(&state).dictation.hotkey.to_string(), "120");
        assert_eq!(messages.try_recv().unwrap()["ev"], "error");
    }

    #[test]
    fn shortcuts_use_mac_names() {
        assert_eq!(label("165"), "Right Option");
        assert_eq!(label("17+18+8"), "Control + Option + Delete");
    }
}
