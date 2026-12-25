//! Shortcut parsing and the push-to-talk state machine.
//!
//! The Windows hook adapter supplies a monotonic timestamp and physical-key
//! information. This module has no platform calls, hooks, threads, or I/O.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const TAP_MAX: f64 = 0.3;
pub const DOUBLE_TAP_WINDOW: f64 = 0.6;
pub const VK_ESC: u16 = 0x1b;
pub const VK_XBUTTON1: u16 = 0x05;
pub const VK_XBUTTON2: u16 = 0x06;
pub const VK_LCTRL: u16 = 0xa2;
pub const VK_RCTRL: u16 = 0xa3;
pub const VK_LALT: u16 = 0xa4;
pub const VK_RALT: u16 = 0xa5;
pub const VK_LSHIFT: u16 = 0xa0;
pub const VK_RSHIFT: u16 = 0xa1;
pub const VK_LWIN: u16 = 0x5b;
pub const VK_RWIN: u16 = 0x5c;
pub const CTRL: u16 = 0x11;
pub const ALT: u16 = 0x12;
pub const SHIFT: u16 = 0x10;
pub const WIN: u16 = 0x5b;
pub const DUMMY_VK: u16 = 0xe8;
pub const ALTGR_FAKE_CTRL_SCAN: u32 = 0x21d;
pub const DEFAULT_HOTKEY: &str = "163";
pub const HEAL_KEYS: [u16; 8] = [
    VK_LWIN, VK_RWIN, VK_LCTRL, VK_RCTRL, VK_LALT, VK_RALT, VK_LSHIFT, VK_RSHIFT,
];

pub fn generic_modifier(vk: u16) -> Option<u16> {
    match vk {
        VK_LCTRL | VK_RCTRL => Some(CTRL),
        VK_LALT | VK_RALT => Some(ALT),
        VK_LSHIFT | VK_RSHIFT => Some(SHIFT),
        VK_LWIN | VK_RWIN => Some(WIN),
        _ => None,
    }
}

pub fn is_modifier(vk: u16) -> bool {
    generic_modifier(vk).is_some()
}

pub fn is_typing_key(vk: u16) -> bool {
    matches!(vk, 0x08 | 0x09 | 0x0d | 0x20 | 0x2e | 0xe2)
        || (0x21..0x29).contains(&vk)
        || (0x30..0x3a).contains(&vk)
        || (0x41..0x5b).contains(&vk)
        || (0x60..0x70).contains(&vk)
        || (0xba..0xc1).contains(&vk)
        || (0xdb..0xe0).contains(&vk)
}

/// Stable labels used by the existing UI. Unknown keys may be localized by the
/// Windows presentation adapter using GetKeyNameTextW.
pub fn key_name(vk: u16) -> String {
    let known = match vk {
        VK_XBUTTON1 => "Mouse Back",
        VK_XBUTTON2 => "Mouse Forward",
        CTRL => "Ctrl",
        ALT => "Alt",
        SHIFT => "Shift",
        WIN => "Win",
        VK_LCTRL => "Left Ctrl",
        VK_RCTRL => "Right Ctrl",
        VK_LALT => "Left Alt",
        VK_RALT => "Right Alt",
        VK_LSHIFT => "Left Shift",
        VK_RSHIFT => "Right Shift",
        VK_RWIN => "Right Win",
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0d => "Enter",
        0x13 => "Pause",
        0x14 => "Caps Lock",
        0x1b => "Esc",
        0x20 => "Space",
        0x21 => "Page Up",
        0x22 => "Page Down",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "Left",
        0x26 => "Up",
        0x27 => "Right",
        0x28 => "Down",
        0x2c => "Print Screen",
        0x2d => "Insert",
        0x2e => "Delete",
        0x5d => "Menu",
        0x90 => "Num Lock",
        0x91 => "Scroll Lock",
        0xa6 => "Browser Back",
        0xa7 => "Browser Forward",
        0xad => "Mute",
        0xae => "Volume Down",
        0xaf => "Volume Up",
        0xb0 => "Next Track",
        0xb1 => "Previous Track",
        0xb3 => "Play/Pause",
        0x6a => "Num *",
        0x6b => "Num +",
        0x6d => "Num -",
        0x6e => "Num .",
        0x6f => "Num /",
        _ => "",
    };
    if !known.is_empty() {
        known.to_owned()
    } else if (0x70..0x88).contains(&vk) {
        format!("F{}", vk - 0x70 + 1)
    } else if (0x60..0x6a).contains(&vk) {
        format!("Num {}", vk - 0x60)
    } else if (0x30..=0x39).contains(&vk) || (0x41..=0x5a).contains(&vk) {
        char::from_u32(u32::from(vk))
            .unwrap_or('\u{fffd}')
            .to_string()
    } else {
        format!("Key {vk:#04x}")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub keys: Vec<u16>,
}

impl Hotkey {
    pub fn parse(spec: &str) -> Result<Self, String> {
        let normalized = match spec {
            "right_ctrl" => "163",
            "right_alt" => "165",
            "f9" => "120",
            "scroll_lock" => "145",
            "pause" => "19",
            _ => spec,
        };
        let keys: Result<Vec<u16>, _> = normalized
            .split('+')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::parse::<u16>)
            .collect();
        match keys {
            Ok(keys) if !keys.is_empty() && keys.iter().all(|&k| k > 0 && k < 0xff) => {
                Ok(Self { keys })
            }
            _ => Err(format!("bad hotkey {spec:?}")),
        }
    }

    pub fn names(&self) -> Vec<String> {
        self.keys.iter().copied().map(key_name).collect()
    }

    pub fn label(&self) -> String {
        self.names().join(" + ")
    }

    fn accepts(token: u16, vk: u16) -> bool {
        vk == token || generic_modifier(vk) == Some(token)
    }

    pub fn involves(&self, vk: u16) -> bool {
        self.keys.iter().any(|&token| Self::accepts(token, vk))
    }

    pub fn matches(&self, down: &BTreeSet<u16>) -> bool {
        self.keys
            .iter()
            .all(|&token| down.iter().any(|&vk| Self::accepts(token, vk)))
            && down.iter().all(|&vk| self.involves(vk))
    }

    pub fn masks_menu(&self) -> bool {
        self.keys
            .iter()
            .any(|&k| matches!(k, ALT | WIN | VK_LALT | VK_RALT | VK_RWIN))
    }

    pub fn uses_mouse(&self) -> bool {
        self.keys
            .iter()
            .any(|&k| matches!(k, VK_XBUTTON1 | VK_XBUTTON2))
    }

    pub fn warning(&self) -> String {
        if self.keys.len() == 1
            && matches!(
                self.keys[0],
                VK_LCTRL | VK_LALT | VK_LSHIFT | VK_RSHIFT | VK_LWIN | VK_RWIN | CTRL | ALT | SHIFT
            )
        {
            format!(
                "{} is part of many shortcuts. Herro only dictates when it's pressed on its own, but a key you rarely use works best.",
                self.label()
            )
        } else {
            String::new()
        }
    }

    pub fn from_capture(pressed: &[u16]) -> (Option<Self>, String) {
        let mut keys = Vec::new();
        for &vk in pressed {
            if !keys.contains(&vk) {
                keys.push(vk);
            }
        }
        if keys.is_empty() || keys == [VK_ESC] {
            return (None, String::new());
        }
        if keys.len() == 1 {
            let vk = keys[0];
            return if is_typing_key(vk) {
                (
                    None,
                    format!(
                        "{} is used for typing. Add a modifier, e.g. Ctrl + {}.",
                        key_name(vk),
                        key_name(vk)
                    ),
                )
            } else {
                (Some(Self { keys }), String::new())
            };
        }
        let mods: BTreeSet<u16> = keys.iter().filter_map(|&k| generic_modifier(k)).collect();
        let others: Vec<u16> = keys.iter().copied().filter(|&k| !is_modifier(k)).collect();
        if others.len() > 1 {
            return (
                None,
                "Use modifier keys (Ctrl, Alt, Shift, Win) plus one other key or mouse button."
                    .to_owned(),
            );
        }
        if others.contains(&VK_ESC) {
            return (
                None,
                "Esc is reserved for cancelling a dictation.".to_owned(),
            );
        }
        if !others.is_empty() && mods == BTreeSet::from([SHIFT]) && is_typing_key(others[0]) {
            return (
                None,
                format!(
                    "Shift + {} types a character. Try Ctrl or Alt instead.",
                    key_name(others[0])
                ),
            );
        }
        let mut result: Vec<u16> = [CTRL, ALT, SHIFT, WIN]
            .into_iter()
            .filter(|k| mods.contains(k))
            .collect();
        result.extend(others);
        (Some(Self { keys: result }), String::new())
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let spec = self.keys.iter().map(u16::to_string).collect::<Vec<_>>();
        formatter.write_str(&spec.join("+"))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum HookEvent {
    Start,
    Stop,
    Cancel { quiet: bool },
    Lock,
    Held { value: bool },
    Capture { keys: Vec<u16>, done: bool },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HandleResult {
    pub suppress: bool,
    pub mask_menu: bool,
    pub events: Vec<HookEvent>,
}

#[derive(Clone, Debug, Default)]
struct Capture {
    pressed: Vec<u16>,
    held: BTreeSet<u16>,
}

#[derive(Clone, Debug)]
pub struct HotkeyState {
    pub hotkey: Hotkey,
    pub enabled: bool,
    down: BTreeSet<u16>,
    suppressed: BTreeSet<u16>,
    capture: Option<Capture>,
    recording: bool,
    locked: bool,
    swallow: bool,
    pressed_at: f64,
    last_tap: Option<f64>,
    held: bool,
    /// Last real input observed. The adapter performs source-equivalent healing
    /// only for a modifier whose latest event was a release.
    pub last_event: BTreeMap<u16, (bool, f64)>,
}

impl HotkeyState {
    pub fn new(hotkey: Hotkey) -> Self {
        Self {
            hotkey,
            enabled: true,
            down: BTreeSet::new(),
            suppressed: BTreeSet::new(),
            capture: None,
            recording: false,
            locked: false,
            swallow: false,
            pressed_at: 0.0,
            last_tap: None,
            held: false,
            last_event: BTreeMap::new(),
        }
    }

    pub fn set_hotkey(&mut self, hotkey: Hotkey) {
        self.hotkey = hotkey;
        self.recording = false;
        self.locked = false;
        self.swallow = false;
        self.pressed_at = 0.0;
        self.last_tap = None;
    }

    pub fn is_down(&self) -> bool {
        self.down.iter().any(|&vk| self.hotkey.involves(vk))
    }

    pub fn is_recording(&self) -> bool {
        self.recording
    }

    pub fn is_locked(&self) -> bool {
        self.locked
    }

    pub fn is_capturing(&self) -> bool {
        self.capture.is_some()
    }

    pub fn needs_mouse(&self) -> bool {
        self.is_capturing() || self.hotkey.uses_mouse()
    }

    pub fn reset(&mut self) {
        self.recording = false;
        self.locked = false;
    }

    pub fn capture(&mut self) {
        self.reset();
        self.capture = Some(Capture::default());
    }

    pub fn cancel_capture(&mut self) {
        self.capture = None;
    }

    /// Remove a key released while hooks were suspended (for example Win+L).
    /// Query physical state only for *other* keys: Windows updates the current
    /// key's async state after the low-level callback has returned.
    pub fn prune(&mut self, current: u16, physically_down: impl Fn(u16) -> bool) {
        self.down
            .retain(|vk| *vk == current || self.suppressed.contains(vk) || physically_down(*vk));
    }

    pub fn handle(&mut self, msg: u32, vk: u16, scan: u32, now: f64) -> HandleResult {
        let mut result = HandleResult::default();
        let down = matches!(msg, 0x100 | 0x104);
        if !matches!(msg, 0x100 | 0x101 | 0x104 | 0x105) {
            return result;
        }
        if vk != DUMMY_VK {
            self.last_event.insert(vk, (down, now));
        }
        if vk == DUMMY_VK || (vk == VK_LCTRL && scan == ALTGR_FAKE_CTRL_SCAN) {
            // HostListener still refreshes the held indication for ignored keys,
            // which matters immediately after changing the configured shortcut.
        } else if self.capture.is_some() {
            self.capture_event(vk, down, &mut result);
        } else if down {
            self.key_down(vk, now, &mut result);
        } else {
            self.key_up(vk, now, &mut result);
        }
        let held = self.is_down();
        if held != self.held {
            self.held = held;
            result.events.push(HookEvent::Held { value: held });
        }
        result
    }

    fn capture_event(&mut self, vk: u16, down: bool, result: &mut HandleResult) {
        let Some(capture) = self.capture.as_mut() else {
            return;
        };
        if down {
            if capture.held.insert(vk) {
                if !capture.pressed.contains(&vk) {
                    capture.pressed.push(vk);
                }
                self.suppressed.insert(vk);
                result.events.push(HookEvent::Capture {
                    keys: capture.pressed.clone(),
                    done: false,
                });
            }
            result.suppress = true;
        } else {
            result.suppress = self.suppressed.remove(&vk);
            if capture.held.remove(&vk) && capture.held.is_empty() {
                result.events.push(HookEvent::Capture {
                    keys: capture.pressed.clone(),
                    done: true,
                });
                self.capture = None;
            }
        }
    }

    fn key_down(&mut self, vk: u16, now: f64, result: &mut HandleResult) {
        if !self.down.insert(vk) {
            result.suppress = self.suppressed.contains(&vk);
            return;
        }
        if !self.enabled {
            return;
        }
        if self.hotkey.involves(vk) {
            if !self.hotkey.matches(&self.down) {
                return;
            }
            result.suppress = !is_modifier(vk);
            if result.suppress {
                self.suppressed.insert(vk);
            }
            result.mask_menu = self.hotkey.masks_menu();
            if self.locked {
                self.locked = false;
                self.recording = false;
                self.swallow = true;
                result.events.push(HookEvent::Stop);
            } else if !self.recording {
                self.pressed_at = now;
                self.recording = true;
                result.events.push(HookEvent::Start);
            }
        } else if vk == VK_ESC && self.recording {
            self.recording = false;
            self.locked = false;
            result.events.push(HookEvent::Cancel { quiet: false });
        } else if self.recording && !self.locked {
            self.recording = false;
            result.events.push(HookEvent::Cancel { quiet: true });
        }
    }

    fn key_up(&mut self, vk: u16, now: f64, result: &mut HandleResult) {
        self.down.remove(&vk);
        result.suppress = self.suppressed.remove(&vk);
        if !self.hotkey.involves(vk) {
            return;
        }
        if self.swallow {
            self.swallow = self.is_down();
            return;
        }
        if !self.recording || self.locked {
            return;
        }
        if now - self.pressed_at < TAP_MAX {
            if self
                .last_tap
                .is_some_and(|last| now - last < DOUBLE_TAP_WINDOW)
            {
                self.locked = true;
                self.last_tap = None;
                result.events.push(HookEvent::Lock);
            } else {
                self.last_tap = Some(now);
                self.recording = false;
                result.events.push(HookEvent::Cancel { quiet: true });
            }
            return;
        }
        self.recording = false;
        result.events.push(HookEvent::Stop);
    }

    /// Pure decision used by the native watchdog. Never heals a key whose most
    /// recent event was a press; real held modifiers must remain held.
    pub fn heal_candidates(
        &self,
        now: f64,
        healed: &BTreeMap<u16, f64>,
        physically_down: impl Fn(u16) -> bool,
    ) -> Vec<u16> {
        HEAL_KEYS
            .into_iter()
            .filter(|vk| {
                self.last_event.get(vk).is_some_and(|&(down, when)| {
                    !down
                        && now - when >= 1.0
                        && now - healed.get(vk).copied().unwrap_or(f64::NEG_INFINITY) >= 5.0
                        && physically_down(*vk)
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOWN: u32 = 0x100;
    const UP: u32 = 0x101;

    fn state(spec: &str) -> HotkeyState {
        HotkeyState::new(Hotkey::parse(spec).expect("valid test shortcut"))
    }

    fn control_events(result: HandleResult) -> Vec<HookEvent> {
        result
            .events
            .into_iter()
            .filter(|event| !matches!(event, HookEvent::Held { .. }))
            .collect()
    }

    #[test]
    fn parse_legacy_labels_and_invalid_specs() {
        assert_eq!(Hotkey::parse("right_ctrl").unwrap().keys, [VK_RCTRL]);
        assert_eq!(Hotkey::parse("17+91").unwrap().label(), "Ctrl + Win");
        assert_eq!(Hotkey::parse("20").unwrap().label(), "Caps Lock");
        for invalid in ["", "0", "255", "-1", "name"] {
            assert!(Hotkey::parse(invalid).is_err());
        }
        assert_eq!(Hotkey::parse("+ 17 + 32+").unwrap().to_string(), "17+32");
    }

    #[test]
    fn exact_chords_and_side_specific_modifiers() {
        let combo = Hotkey::parse("17+32").unwrap();
        assert!(combo.matches(&BTreeSet::from([VK_LCTRL, 32])));
        assert!(combo.matches(&BTreeSet::from([VK_RCTRL, 32])));
        assert!(!combo.matches(&BTreeSet::from([VK_LCTRL])));
        assert!(!combo.matches(&BTreeSet::from([VK_LCTRL, VK_LSHIFT, 32])));
        assert!(
            !Hotkey::parse("163")
                .unwrap()
                .matches(&BTreeSet::from([VK_LCTRL]))
        );
    }

    #[test]
    fn captured_shortcuts_match_original_validation() {
        let cases: &[(&[u16], Option<&str>, &str)] = &[
            (&[VK_RCTRL], Some("163"), ""),
            (&[VK_LCTRL, VK_LWIN], Some("17+91"), ""),
            (&[VK_LWIN, VK_LCTRL], Some("17+91"), ""),
            (&[VK_RCTRL, VK_LSHIFT, 32], Some("17+16+32"), ""),
            (&[20], Some("20"), ""),
            (&[120], Some("120"), ""),
            (&[VK_LCTRL, VK_RCTRL], Some("17"), ""),
            (&[65], None, "typing"),
            (&[32], None, "typing"),
            (&[VK_LSHIFT, 65], None, "types a character"),
            (&[VK_LCTRL, 65, 32], None, "one other key"),
            (&[VK_ESC], None, ""),
            (&[VK_LCTRL, VK_ESC], None, "reserved"),
            (&[], None, ""),
            (&[6], Some("6"), ""),
            (&[VK_LCTRL, 5], Some("17+5"), ""),
            (&[5, 6], None, "one other key"),
        ];
        for &(pressed, expected, error) in cases {
            let (got, message) = Hotkey::from_capture(pressed);
            assert_eq!(got.map(|key| key.to_string()).as_deref(), expected);
            assert!(message.contains(error), "{pressed:?}: {message}");
        }
    }

    #[test]
    fn held_modifier_and_caps_lock_start_and_stop() {
        for (spec, vk, suppress) in [("163", VK_RCTRL, false), ("20", 20, true)] {
            let mut key = state(spec);
            let down = key.handle(DOWN, vk, 0, 1000.0);
            assert_eq!(down.suppress, suppress);
            assert_eq!(control_events(down), [HookEvent::Start]);
            let up = key.handle(UP, vk, 0, 1001.0);
            assert_eq!(up.suppress, suppress);
            assert_eq!(control_events(up), [HookEvent::Stop]);
        }
    }

    #[test]
    fn combination_suppression_autorepeat_and_extra_shift() {
        let mut key = state("17+32");
        assert!(!key.handle(DOWN, VK_LCTRL, 0, 1000.0).suppress);
        let down = key.handle(DOWN, 32, 0, 1000.0);
        assert!(down.suppress);
        assert_eq!(control_events(down), [HookEvent::Start]);
        assert!(key.handle(DOWN, 32, 0, 1000.1).suppress);
        let up = key.handle(UP, 32, 0, 1001.0);
        assert!(up.suppress);
        assert_eq!(control_events(up), [HookEvent::Stop]);
        assert!(!key.handle(UP, VK_LCTRL, 0, 1001.0).suppress);
        key.handle(DOWN, VK_LSHIFT, 0, 1002.0);
        key.handle(DOWN, VK_LCTRL, 0, 1002.0);
        assert_eq!(key.handle(DOWN, 32, 0, 1002.0), HandleResult::default());
    }

    #[test]
    fn unrelated_key_cancels_normal_hold_and_escape_cancels_loudly() {
        let mut key = state("163");
        key.handle(DOWN, VK_RCTRL, 0, 1000.0);
        assert_eq!(
            control_events(key.handle(DOWN, 67, 0, 1000.1)),
            [HookEvent::Cancel { quiet: true }]
        );
        key.handle(UP, 67, 0, 1001.0);
        assert!(control_events(key.handle(UP, VK_RCTRL, 0, 1001.0)).is_empty());
        let mut key = state("120");
        key.handle(DOWN, 120, 0, 1000.0);
        assert_eq!(
            control_events(key.handle(DOWN, VK_ESC, 0, 1000.1)),
            [HookEvent::Cancel { quiet: false }]
        );
    }

    #[test]
    fn double_tap_locks_then_next_chord_finishes() {
        let mut key = state("17+91");
        let mut events = Vec::new();
        for time in [1000.0, 1000.18] {
            events.extend(control_events(key.handle(DOWN, VK_LCTRL, 0, time)));
            events.extend(control_events(key.handle(DOWN, VK_LWIN, 0, time)));
            events.extend(control_events(key.handle(UP, VK_LWIN, 0, time + 0.08)));
            events.extend(control_events(key.handle(UP, VK_LCTRL, 0, time + 0.08)));
        }
        assert_eq!(
            events,
            [
                HookEvent::Start,
                HookEvent::Cancel { quiet: true },
                HookEvent::Start,
                HookEvent::Lock
            ]
        );
        assert!(key.is_locked());
        assert!(control_events(key.handle(DOWN, 65, 0, 1001.0)).is_empty());
        key.handle(UP, 65, 0, 1001.0);
        key.handle(DOWN, VK_LCTRL, 0, 1003.0);
        assert_eq!(
            control_events(key.handle(DOWN, VK_LWIN, 0, 1003.0)),
            [HookEvent::Stop]
        );
        key.handle(UP, VK_LCTRL, 0, 1003.1);
        assert!(key.is_down());
        assert!(control_events(key.handle(UP, VK_LWIN, 0, 1003.1)).is_empty());
        assert!(!key.is_down());
    }

    #[test]
    fn first_tap_just_after_process_start_is_not_double_tap() {
        let mut key = state("6");
        key.handle(DOWN, 6, 0, 0.01);
        assert_eq!(
            control_events(key.handle(UP, 6, 0, 0.09)),
            [HookEvent::Cancel { quiet: true }]
        );
        assert!(!key.is_locked());
    }

    #[test]
    fn mouse_hold_combo_and_double_tap() {
        let mut key = state("5");
        assert_eq!(key.hotkey.label(), "Mouse Back");
        assert!(key.needs_mouse());
        assert!(key.handle(DOWN, 5, 0, 1000.0).suppress);
        assert!(key.handle(UP, 5, 0, 1001.0).suppress);
        let mut key = state("6");
        let mut events = Vec::new();
        for time in [1000.0, 1000.18] {
            events.extend(control_events(key.handle(DOWN, 6, 0, time)));
            events.extend(control_events(key.handle(UP, 6, 0, time + 0.08)));
        }
        key.handle(DOWN, 65, 0, 1001.0);
        key.handle(UP, 65, 0, 1001.0);
        events.extend(control_events(key.handle(DOWN, 6, 0, 1003.0)));
        events.extend(control_events(key.handle(UP, 6, 0, 1003.0)));
        assert_eq!(
            events,
            [
                HookEvent::Start,
                HookEvent::Cancel { quiet: true },
                HookEvent::Start,
                HookEvent::Lock,
                HookEvent::Stop
            ]
        );
    }

    #[test]
    fn altgr_fake_ctrl_and_dummy_are_ignored() {
        let mut key = state("165");
        assert_eq!(
            key.handle(DOWN, VK_LCTRL, ALTGR_FAKE_CTRL_SCAN, 1000.0),
            HandleResult::default()
        );
        assert_eq!(
            key.handle(DOWN, DUMMY_VK, 0, 1000.0),
            HandleResult::default()
        );
        assert_eq!(
            control_events(key.handle(DOWN, VK_RALT, 0, 1000.0)),
            [HookEvent::Start]
        );
        key.handle(UP, VK_LCTRL, ALTGR_FAKE_CTRL_SCAN, 1001.0);
        assert_eq!(
            control_events(key.handle(UP, VK_RALT, 0, 1001.0)),
            [HookEvent::Stop]
        );
    }

    #[test]
    fn capture_swallows_only_keys_pressed_during_capture() {
        let mut key = state("163");
        key.capture();
        assert!(key.needs_mouse());
        assert!(key.handle(DOWN, VK_LCTRL, 0, 1000.0).suppress);
        assert!(key.handle(DOWN, VK_LWIN, 0, 1000.0).suppress);
        assert!(key.handle(UP, VK_LCTRL, 0, 1000.1).suppress);
        let up = key.handle(UP, VK_LWIN, 0, 1000.1);
        assert!(up.suppress);
        assert_eq!(
            up.events,
            [HookEvent::Capture {
                keys: vec![VK_LCTRL, VK_LWIN],
                done: true
            }]
        );
        assert!(!key.needs_mouse());
        key.handle(DOWN, 65, 0, 1001.0);
        key.capture();
        assert!(!key.handle(UP, 65, 0, 1001.1).suppress);
    }

    #[test]
    fn cancel_capture_preserves_release_suppression() {
        let mut key = state("163");
        key.capture();
        assert!(key.handle(DOWN, 65, 0, 1000.0).suppress);
        key.cancel_capture();
        assert!(key.handle(UP, 65, 0, 1001.0).suppress);
    }

    #[test]
    fn paused_keys_pass_through_and_releases_are_observed() {
        let mut key = state("163");
        key.enabled = false;
        let down = key.handle(DOWN, VK_RCTRL, 0, 1000.0);
        assert!(!down.suppress);
        assert!(control_events(down).is_empty());
        let up = key.handle(UP, VK_RCTRL, 0, 1001.0);
        assert!(!up.suppress);
        assert!(control_events(up).is_empty());
        assert_eq!(key.last_event[&VK_RCTRL], (false, 1001.0));
    }

    #[test]
    fn prune_preserves_current_and_suppressed_keys() {
        let mut key = state("17+32");
        key.handle(DOWN, VK_LCTRL, 0, 1000.0);
        key.handle(DOWN, 32, 0, 1000.0);
        key.prune(65, |_| false);
        assert!(key.down.contains(&32));
        assert!(!key.down.contains(&VK_LCTRL));
    }

    #[test]
    fn held_events_only_on_changes() {
        let mut key = state("17+32");
        assert_eq!(
            key.handle(DOWN, VK_LCTRL, 0, 1000.0).events,
            [HookEvent::Held { value: true }]
        );
        assert_eq!(key.handle(DOWN, 32, 0, 1000.0).events, [HookEvent::Start]);
        key.handle(UP, 32, 0, 1001.0);
        assert_eq!(
            key.handle(UP, VK_LCTRL, 0, 1001.0).events,
            [HookEvent::Held { value: false }]
        );
    }

    #[test]
    fn ignored_event_refreshes_held_after_configuration_change() {
        let mut key = state("163");
        key.handle(DOWN, VK_RCTRL, 0, 1000.0);
        key.set_hotkey(Hotkey::parse("6").unwrap());
        assert_eq!(
            key.handle(DOWN, DUMMY_VK, 0, 1000.1).events,
            [HookEvent::Held { value: false }]
        );
    }

    #[test]
    fn healer_requires_observed_release_and_rate_limit() {
        let mut key = state("163");
        key.handle(DOWN, VK_LWIN, 0, 1000.0);
        assert!(
            key.heal_candidates(1005.0, &BTreeMap::new(), |_| true)
                .is_empty()
        );
        key.handle(UP, VK_LWIN, 0, 1005.0);
        assert!(
            key.heal_candidates(1005.5, &BTreeMap::new(), |_| true)
                .is_empty()
        );
        assert_eq!(
            key.heal_candidates(1007.0, &BTreeMap::new(), |_| true),
            [VK_LWIN]
        );
        assert!(
            key.heal_candidates(1008.0, &BTreeMap::from([(VK_LWIN, 1007.0)]), |_| true)
                .is_empty()
        );
        assert!(
            key.heal_candidates(1012.0, &BTreeMap::new(), |_| false)
                .is_empty()
        );
    }
}
