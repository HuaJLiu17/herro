//! The few macOS C functions Herro calls, plus an owner for Core Foundation
//! objects. Everything else in `macos/` goes through the safe helpers here.
#![allow(non_upper_case_globals)]
use std::ffi::{c_char, c_void};

pub type CFTypeRef = *const c_void;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGPoint {
    pub x: f64,
    pub y: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGSize {
    pub width: f64,
    pub height: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}

impl CGRect {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.origin.x
            && y >= self.origin.y
            && x < self.origin.x + self.size.width
            && y < self.origin.y + self.size.height
    }
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CFRange {
    pub location: isize,
    pub length: isize,
}

pub const AX_POINT: u32 = 1;
pub const AX_SIZE: u32 = 2;
pub const AX_RANGE: u32 = 4;

pub const FLAG_SHIFT: u64 = 0x0002_0000;
pub const FLAG_CONTROL: u64 = 0x0004_0000;
pub const FLAG_OPTION: u64 = 0x0008_0000;
pub const FLAG_COMMAND: u64 = 0x0010_0000;

/// Hardware state, unaffected by events that programs post.
pub const HID_STATE: i32 = 1;
/// Marks input that Herro sends, so its own shortcut helper ignores it.
pub const OWN_INPUT: i64 = 0x4845_5252;
pub const EVENT_USER_DATA: u32 = 42;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: CFTypeRef);
    fn CFRetain(value: CFTypeRef) -> CFTypeRef;
    fn CFHash(value: CFTypeRef) -> usize;
    fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
    fn CFGetTypeID(value: CFTypeRef) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFURLGetTypeID() -> usize;
    fn CFURLGetString(url: CFTypeRef) -> CFTypeRef;
    fn CFStringCreateWithBytes(
        allocator: CFTypeRef,
        bytes: *const u8,
        length: isize,
        encoding: u32,
        external: u8,
    ) -> CFTypeRef;
    fn CFStringGetLength(text: CFTypeRef) -> isize;
    fn CFStringGetCharacters(text: CFTypeRef, range: CFRange, buffer: *mut u16);
    fn CFArrayGetCount(array: CFTypeRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
    fn CFDictionaryGetValue(dictionary: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
    fn CFNumberGetValue(number: CFTypeRef, kind: isize, value: *mut c_void) -> u8;
    static kCFBooleanTrue: CFTypeRef;
    pub static kCFRunLoopCommonModes: CFTypeRef;
    pub static kCFRunLoopDefaultMode: CFTypeRef;
    pub fn CFRunLoopGetCurrent() -> CFTypeRef;
    pub fn CFRunLoopAddSource(run_loop: CFTypeRef, source: CFTypeRef, mode: CFTypeRef);
    pub fn CFRunLoopRunInMode(mode: CFTypeRef, seconds: f64, return_after_source: u8) -> i32;
    pub fn CFMachPortCreateRunLoopSource(
        allocator: CFTypeRef,
        port: CFTypeRef,
        order: isize,
    ) -> CFTypeRef;
    pub fn CFMachPortInvalidate(port: CFTypeRef);
}

pub type TapCallback = unsafe extern "C" fn(*mut c_void, u32, CFTypeRef, *mut c_void) -> CFTypeRef;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    pub fn AXIsProcessTrusted() -> u8;
    pub fn AXUIElementCreateSystemWide() -> CFTypeRef;
    pub fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    pub fn AXUIElementCopyAttributeValue(
        element: CFTypeRef,
        name: CFTypeRef,
        value: *mut CFTypeRef,
    ) -> i32;
    pub fn AXUIElementCopyParameterizedAttributeValue(
        element: CFTypeRef,
        name: CFTypeRef,
        parameter: CFTypeRef,
        value: *mut CFTypeRef,
    ) -> i32;
    pub fn AXUIElementSetAttributeValue(
        element: CFTypeRef,
        name: CFTypeRef,
        value: CFTypeRef,
    ) -> i32;
    pub fn AXUIElementIsAttributeSettable(
        element: CFTypeRef,
        name: CFTypeRef,
        settable: *mut u8,
    ) -> i32;
    pub fn AXUIElementCopyElementAtPosition(
        element: CFTypeRef,
        x: f32,
        y: f32,
        found: *mut CFTypeRef,
    ) -> i32;
    pub fn AXUIElementGetPid(element: CFTypeRef, pid: *mut i32) -> i32;
    pub fn AXUIElementPerformAction(element: CFTypeRef, action: CFTypeRef) -> i32;
    pub fn AXUIElementSetMessagingTimeout(element: CFTypeRef, seconds: f32) -> i32;
    pub fn AXValueCreate(kind: u32, value: *const c_void) -> CFTypeRef;
    pub fn AXValueGetValue(value: CFTypeRef, kind: u32, out: *mut c_void) -> u8;

    pub fn CGEventCreate(source: CFTypeRef) -> CFTypeRef;
    pub fn CGEventGetLocation(event: CFTypeRef) -> CGPoint;
    pub fn CGEventGetFlags(event: CFTypeRef) -> u64;
    pub fn CGEventSetFlags(event: CFTypeRef, flags: u64);
    pub fn CGEventGetIntegerValueField(event: CFTypeRef, field: u32) -> i64;
    pub fn CGEventSetIntegerValueField(event: CFTypeRef, field: u32, value: i64);
    pub fn CGEventCreateKeyboardEvent(source: CFTypeRef, key: u16, down: u8) -> CFTypeRef;
    pub fn CGEventPost(tap: u32, event: CFTypeRef);
    pub fn CGEventSourceFlagsState(state: i32) -> u64;
    pub fn CGEventSourceKeyState(state: i32, key: u16) -> u8;
    pub fn CGEventSourceButtonState(state: i32, button: u32) -> u8;
    pub fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events: u64,
        callback: TapCallback,
        user: *mut c_void,
    ) -> CFTypeRef;
    pub fn CGEventTapEnable(tap: CFTypeRef, enable: u8);
    pub fn CGPreflightListenEventAccess() -> u8;
    pub fn CGRequestListenEventAccess() -> u8;
    pub fn CGPreflightPostEventAccess() -> u8;
    pub fn CGRequestPostEventAccess() -> u8;
    /// Not in Apple's public headers, but window managers have relied on it for
    /// years. It turns an accessibility window into its window number.
    pub fn _AXUIElementGetWindow(element: CFTypeRef, window: *mut u32) -> i32;
    fn CGGetDisplaysWithPoint(point: CGPoint, limit: u32, ids: *mut u32, found: *mut u32) -> i32;
    fn CGRectMakeWithDictionaryRepresentation(dictionary: CFTypeRef, rect: *mut CGRect) -> u8;
    pub fn CGEventCreateMouseEvent(
        source: CFTypeRef,
        kind: u32,
        point: CGPoint,
        button: u32,
    ) -> CFTypeRef;
    fn CGWindowListCopyWindowInfo(options: u32, window: u32) -> CFTypeRef;
}

unsafe extern "C" {
    pub fn herro_speech_prepare(
        model: *const c_char,
        language: *const c_char,
        message: *mut *mut c_char,
    ) -> i32;
    pub fn herro_speech_transcribe(
        samples: *const f32,
        count: isize,
        model: *const c_char,
        language: *const c_char,
        words: *const c_char,
        message: *mut *mut c_char,
    ) -> i32;
    pub fn herro_speech_free(text: *mut c_char);
}

/// One retained Core Foundation object, released exactly once.
pub struct Cf(CFTypeRef);

impl Cf {
    /// Takes ownership of a reference returned by a Create or Copy function.
    ///
    /// # Safety
    /// `value` must be null or a reference the caller owns.
    pub unsafe fn owned(value: CFTypeRef) -> Option<Self> {
        (!value.is_null()).then_some(Self(value))
    }

    /// Retains a borrowed reference.
    ///
    /// # Safety
    /// `value` must be null or valid for the duration of this call.
    pub unsafe fn borrowed(value: CFTypeRef) -> Option<Self> {
        // SAFETY: guaranteed by the caller; retaining makes this value ours.
        (!value.is_null()).then(|| Self(unsafe { CFRetain(value) }))
    }

    pub fn string(text: &str) -> Self {
        // SAFETY: the bytes are valid UTF-8 and are copied during the call.
        let value = unsafe {
            CFStringCreateWithBytes(
                std::ptr::null(),
                text.as_ptr(),
                text.len() as isize,
                0x0800_0100,
                0,
            )
        };
        assert!(!value.is_null(), "UTF-8 text always converts");
        Self(value)
    }

    pub fn yes() -> Self {
        // SAFETY: the constant is valid for the life of the process.
        unsafe { Self::borrowed(kCFBooleanTrue) }.expect("system constant")
    }

    pub fn raw(&self) -> CFTypeRef {
        self.0
    }

    pub fn hash(&self) -> i64 {
        // SAFETY: self holds a valid object. The top bit is cleared so the
        // value always fits the signed numbers used in stored identities.
        (unsafe { CFHash(self.0) } as u64 & i64::MAX as u64) as i64
    }

    fn is(&self, kind: usize) -> bool {
        // SAFETY: self holds a valid object.
        unsafe { CFGetTypeID(self.0) == kind }
    }

    pub fn utf16(&self) -> Option<Vec<u16>> {
        // SAFETY: the type is checked first, and the buffer holds exactly the
        // number of units that Core Foundation reports.
        unsafe {
            if !self.is(CFStringGetTypeID()) {
                return None;
            }
            let length = CFStringGetLength(self.0);
            let mut units = vec![0u16; length as usize];
            CFStringGetCharacters(
                self.0,
                CFRange {
                    location: 0,
                    length,
                },
                units.as_mut_ptr(),
            );
            Some(units)
        }
    }

    pub fn text(&self) -> Option<String> {
        // SAFETY: a URL lends its string, which `borrowed` retains.
        if self.is(unsafe { CFURLGetTypeID() }) {
            return unsafe { Self::borrowed(CFURLGetString(self.0)) }?.text();
        }
        self.utf16().map(|units| String::from_utf16_lossy(&units))
    }

    pub fn number(&self) -> Option<i64> {
        let mut value = 0i64;
        // SAFETY: the type is checked, and kind 4 writes one signed 64-bit value.
        let read = unsafe {
            self.is(CFNumberGetTypeID())
                && CFNumberGetValue(self.0, 4, (&raw mut value).cast()) != 0
        };
        read.then_some(value)
    }

    pub fn items(&self, limit: usize) -> Vec<Cf> {
        // SAFETY: the type is checked, indexes stay in range, and each borrowed
        // item is retained while the array still owns it.
        unsafe {
            if !self.is(CFArrayGetTypeID()) {
                return Vec::new();
            }
            (0..CFArrayGetCount(self.0).min(limit as isize))
                .filter_map(|index| Self::borrowed(CFArrayGetValueAtIndex(self.0, index)))
                .collect()
        }
    }

    fn entry(&self, key: &str) -> Option<Cf> {
        let key = Cf::string(key);
        // SAFETY: only used on dictionaries from the window list below.
        unsafe { Self::borrowed(CFDictionaryGetValue(self.0, key.0)) }
    }
}

impl Clone for Cf {
    fn clone(&self) -> Self {
        // SAFETY: self holds a valid object.
        Self(unsafe { CFRetain(self.0) })
    }
}

impl PartialEq for Cf {
    fn eq(&self, other: &Self) -> bool {
        // SAFETY: both values are valid objects.
        unsafe { CFEqual(self.0, other.0) != 0 }
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        // SAFETY: this is the one reference this value owns.
        unsafe { CFRelease(self.0) }
    }
}

pub struct Window {
    pub id: u64,
    pub pid: i32,
    pub layer: i64,
    pub rect: CGRect,
}

/// The display under a point. Zero means the point is on no display.
pub fn display_at(x: f64, y: f64) -> u32 {
    let (mut id, mut found) = (0u32, 0u32);
    // SAFETY: writes at most one display number and one count.
    unsafe { CGGetDisplaysWithPoint(CGPoint { x, y }, 1, &mut id, &mut found) };
    if found == 0 { 0 } else { id }
}

/// Windows on screen, front to back. Titles and contents are never requested.
pub fn windows() -> Vec<Window> {
    // SAFETY: options 1 and 16 mean on-screen windows without the desktop. The
    // returned array is owned here.
    let Some(list) = (unsafe { Cf::owned(CGWindowListCopyWindowInfo(1 | 16, 0)) }) else {
        return Vec::new();
    };
    list.items(1024)
        .iter()
        .filter_map(|window| {
            let mut rect = CGRect::default();
            let bounds = window.entry("kCGWindowBounds")?;
            // SAFETY: this key always holds a rectangle dictionary.
            unsafe { CGRectMakeWithDictionaryRepresentation(bounds.raw(), &mut rect) };
            Some(Window {
                rect,
                id: window.entry("kCGWindowNumber")?.number()? as u64,
                pid: window.entry("kCGWindowOwnerPID")?.number()? as i32,
                layer: window.entry("kCGWindowLayer")?.number()?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_numbers_and_ownership_round_trip() {
        let text = Cf::string("Héllo 👋");
        assert_eq!(text.text().as_deref(), Some("Héllo 👋"));
        assert_eq!(text.utf16().unwrap().len(), 8);
        assert!(text.number().is_none());
        assert!(text.items(10).is_empty());
        let copy = text.clone();
        drop(text);
        assert!(copy == Cf::string("Héllo 👋"));
        assert!(copy.hash() >= 0);
    }
}
