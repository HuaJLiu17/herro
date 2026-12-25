"""Global push-to-talk hotkey: any key, key combination, or mouse side button.

Hold the shortcut to dictate; release to transcribe. Double-tap to dictate hands-free,
then press once more to finish. Esc cancels. Pressing another key while the
shortcut is held is treated as a normal shortcut and cancels the dictation.

Works on raw virtual-key codes from the low-level keyboard and mouse hooks so left/right
modifiers can be told apart and the shortcut's non-modifier key can be kept
from reaching the focused app.
"""
from __future__ import annotations

import ctypes
import logging
import threading
import time
from collections.abc import Callable
from dataclasses import dataclass

log = logging.getLogger("herro.hotkey")

TAP_MAX = 0.3  # a press shorter than this is a tap, not a dictation
DOUBLE_TAP_WINDOW = 0.6  # two taps within this window lock hands-free mode

VK_ESC = 0x1B
VK_XBUTTON1, VK_XBUTTON2 = 0x05, 0x06  # mouse Back / Forward side buttons
WM_XBUTTONDOWN, WM_XBUTTONUP = 0x020B, 0x020C
VK_LCTRL, VK_RCTRL, VK_LALT, VK_RALT = 0xA2, 0xA3, 0xA4, 0xA5
VK_LSHIFT, VK_RSHIFT, VK_LWIN, VK_RWIN = 0xA0, 0xA1, 0x5B, 0x5C
# Generic modifier tokens (used in combinations) and the physical keys they accept.
CTRL, ALT, SHIFT, WIN = 0x11, 0x12, 0x10, 0x5B
GENERIC = {CTRL: (VK_LCTRL, VK_RCTRL), ALT: (VK_LALT, VK_RALT), SHIFT: (VK_LSHIFT, VK_RSHIFT), WIN: (VK_LWIN, VK_RWIN)}
TO_GENERIC = {phys: gen for gen, keys in GENERIC.items() for phys in keys}
MODIFIERS = set(TO_GENERIC)
MODIFIER_ORDER = [CTRL, ALT, SHIFT, WIN]
MENU_KEYS = {VK_LALT, VK_RALT, VK_LWIN, VK_RWIN}
DUMMY_VK = 0xE8  # unassigned; tapped to stop a lone Alt/Win release opening menus
ALTGR_FAKE_CTRL_SCAN = 0x21D

DEFAULT_HOTKEY = str(VK_RCTRL)
LEGACY = {"right_ctrl": "163", "right_alt": "165", "f9": "120", "scroll_lock": "145", "pause": "19"}

# Keys that would break normal typing if used on their own.
TYPING_KEYS = (
    {0x08, 0x09, 0x0D, 0x20, 0x2E, 0xE2}
    | set(range(0x21, 0x29))  # PgUp, PgDn, End, Home, arrows
    | set(range(0x30, 0x3A))
    | set(range(0x41, 0x5B))
    | set(range(0x60, 0x70))  # numpad
    | set(range(0xBA, 0xC1))
    | set(range(0xDB, 0xE0))
)

NAMES = {
    VK_XBUTTON1: "Mouse Back", VK_XBUTTON2: "Mouse Forward",
    CTRL: "Ctrl", ALT: "Alt", SHIFT: "Shift", WIN: "Win",
    VK_LCTRL: "Left Ctrl", VK_RCTRL: "Right Ctrl", VK_LALT: "Left Alt", VK_RALT: "Right Alt",
    VK_LSHIFT: "Left Shift", VK_RSHIFT: "Right Shift", VK_RWIN: "Right Win",
    0x08: "Backspace", 0x09: "Tab", 0x0D: "Enter", 0x13: "Pause", 0x14: "Caps Lock", 0x1B: "Esc",
    0x20: "Space", 0x21: "Page Up", 0x22: "Page Down", 0x23: "End", 0x24: "Home", 0x25: "Left",
    0x26: "Up", 0x27: "Right", 0x28: "Down", 0x2C: "Print Screen", 0x2D: "Insert", 0x2E: "Delete",
    0x5D: "Menu", 0x90: "Num Lock", 0x91: "Scroll Lock",
    0xA6: "Browser Back", 0xA7: "Browser Forward", 0xAD: "Mute", 0xAE: "Volume Down", 0xAF: "Volume Up",
    0xB0: "Next Track", 0xB1: "Previous Track", 0xB3: "Play/Pause",
    0x6A: "Num *", 0x6B: "Num +", 0x6D: "Num -", 0x6E: "Num .", 0x6F: "Num /",
    **{0x70 + i: f"F{i + 1}" for i in range(24)},
    **{0x60 + i: f"Num {i}" for i in range(10)},
}


def key_name(vk: int) -> str:
    if vk in NAMES:
        return NAMES[vk]
    if 0x30 <= vk <= 0x39 or 0x41 <= vk <= 0x5A:
        return chr(vk)
    try:
        user32 = ctypes.windll.user32
        scan = user32.MapVirtualKeyW(vk, 0)
        buf = ctypes.create_unicode_buffer(32)
        if scan and user32.GetKeyNameTextW(scan << 16, buf, 32):
            return buf.value.title() if len(buf.value) > 1 else buf.value
    except OSError:
        pass
    return f"Key {vk:#04x}"


@dataclass(frozen=True)
class Hotkey:
    keys: tuple[int, ...]

    @classmethod
    def parse(cls, spec: str) -> "Hotkey":
        spec = LEGACY.get(spec, spec)
        keys = tuple(int(part) for part in spec.split("+") if part.strip())
        if not keys or any(not 0 < k < 0xFF for k in keys):
            raise ValueError(f"bad hotkey {spec!r}")
        return cls(keys)

    def __str__(self) -> str:
        return "+".join(str(k) for k in self.keys)

    @property
    def names(self) -> list[str]:
        return [key_name(k) for k in self.keys]

    @property
    def label(self) -> str:
        return " + ".join(self.names)

    def _accepts(self, token: int, vk: int) -> bool:
        return vk == token or (token in GENERIC and vk in GENERIC[token])

    def involves(self, vk: int) -> bool:
        return any(self._accepts(t, vk) for t in self.keys)

    def matches(self, down: set[int]) -> bool:
        """True when exactly this shortcut is held: every key present and nothing else."""
        return all(any(self._accepts(t, v) for v in down) for t in self.keys) and all(
            self.involves(v) for v in down
        )

    @property
    def masks_menu(self) -> bool:
        return any(t in (ALT, WIN) or t in MENU_KEYS for t in self.keys)

    @property
    def warning(self) -> str:
        """Advice for shortcuts that are likely to get in the way."""
        if len(self.keys) == 1 and self.keys[0] in (VK_LCTRL, VK_LALT, VK_LSHIFT, VK_RSHIFT, VK_LWIN, VK_RWIN,
                                                     CTRL, ALT, SHIFT, WIN):
            return (f"{self.label} is part of many shortcuts. Herro only dictates when it's pressed on its own, "
                    "but a key you rarely use works best.")
        return ""

    @classmethod
    def from_capture(cls, pressed: tuple[int, ...]) -> tuple["Hotkey | None", str]:
        """Turn the keys pressed while recording a shortcut into a Hotkey, or explain why not."""
        keys = list(dict.fromkeys(pressed))
        if not keys or keys == [VK_ESC]:
            return None, ""
        if len(keys) == 1:
            vk = keys[0]
            if vk in TYPING_KEYS:
                return None, f"{key_name(vk)} is used for typing. Add a modifier, e.g. Ctrl + {key_name(vk)}."
            return cls((vk,)), ""
        mods = {TO_GENERIC[k] for k in keys if k in MODIFIERS}
        others = [k for k in keys if k not in MODIFIERS]
        if len(others) > 1:
            return None, "Use modifier keys (Ctrl, Alt, Shift, Win) plus one other key or mouse button."
        if VK_ESC in others:
            return None, "Esc is reserved for cancelling a dictation."
        if others and mods == {SHIFT} and others[0] in TYPING_KEYS:
            return None, f"Shift + {key_name(others[0])} types a character. Try Ctrl or Alt instead."
        if not others and len(mods) == 1:
            return cls((mods.pop(),)), ""  # e.g. both Ctrl keys at once
        return cls(tuple(m for m in MODIFIER_ORDER if m in mods) + tuple(others)), ""


def _physically_down(vk: int) -> bool:
    return bool(ctypes.windll.user32.GetAsyncKeyState(vk) & 0x8000)


def _tap_dummy() -> None:
    user32 = ctypes.windll.user32
    user32.keybd_event(DUMMY_VK, 0, 0, 0)
    user32.keybd_event(DUMMY_VK, 0, 2, 0)


class HotkeyListener:
    def __init__(
        self,
        spec: str,
        on_start: Callable[[], None],
        on_stop: Callable[[], None],
        on_cancel: Callable[[bool], None],
        on_lock: Callable[[], None],
    ):
        # The Rust presentation process uses only Hotkey's names/formatting.
        # Import the Python hook backend only when a legacy listener is built.
        from pynput import keyboard
        self.on_start, self.on_stop, self.on_cancel, self.on_lock = on_start, on_stop, on_cancel, on_lock
        self.enabled = True
        self._down: set[int] = set()
        self._suppressed: set[int] = set()
        self._capture: dict | None = None
        self._lock = threading.Lock()  # keyboard and mouse hooks run on separate threads
        self._mouse_lock = threading.Lock()
        self._mouse: mouse.Listener | None = None
        self._started = False
        self.set_hotkey(spec)
        self._listener = keyboard.Listener(win32_event_filter=self._filter)

    def set_hotkey(self, spec: str) -> None:
        self.hotkey = Hotkey.parse(spec)
        self._recording = False
        self._locked = False
        self._swallow = False
        self._pressed_at = 0.0
        self._last_tap = 0.0
        self._sync_mouse()

    @property
    def is_down(self) -> bool:
        return any(self.hotkey.involves(v) for v in self._down)

    def start(self) -> None:
        self._started = True
        self._listener.start()
        self._sync_mouse()

    def stop(self) -> None:
        self._started = False
        self._listener.stop()
        self._sync_mouse()

    def _sync_mouse(self) -> None:
        """Hook the mouse only while a side-button shortcut is set or a shortcut is being recorded.

        A low-level mouse hook sees every movement system-wide, so don't keep one around needlessly.
        """
        need = self._started and (
            self._capture is not None or any(k in (VK_XBUTTON1, VK_XBUTTON2) for k in self.hotkey.keys)
        )
        with self._mouse_lock:
            if need and self._mouse is None:
                from pynput import mouse
                listener = None

                def event_filter(msg, data):
                    return self._mouse_filter(listener, msg, data)

                listener = mouse.Listener(win32_event_filter=event_filter)
                listener.start()
                self._mouse = listener
            elif not need and self._mouse is not None:
                self._mouse.stop()
                self._mouse = None

    def reset(self) -> None:
        """Forget any in-progress dictation (e.g. after an error)."""
        self._recording = self._locked = False

    # --- shortcut recording ---------------------------------------------------
    def capture(self, callback: Callable[[tuple[int, ...], bool], None]) -> None:
        """Record the next shortcut. callback(keys, finished) runs on the hook thread."""
        self.reset()
        self._capture = {"pressed": [], "held": set(), "cb": callback}
        self._sync_mouse()

    def cancel_capture(self) -> None:
        self._capture = None
        self._sync_mouse()

    def _capture_event(self, vk: int, down: bool) -> bool:
        c = self._capture
        if down:
            if vk not in c["held"]:
                c["held"].add(vk)
                if vk not in c["pressed"]:
                    c["pressed"].append(vk)
                self._suppressed.add(vk)
                c["cb"](tuple(c["pressed"]), False)
            return True
        was_suppressed = vk in self._suppressed
        self._suppressed.discard(vk)
        if vk in c["held"]:
            c["held"].discard(vk)
            if not c["held"]:
                self._capture = None
                c["cb"](tuple(c["pressed"]), True)
                # Not from inside the hook callback: stopping a hook blocks on its thread.
                threading.Thread(target=self._sync_mouse, daemon=True).start()
        return was_suppressed

    # --- hook ------------------------------------------------------------------
    def _filter(self, msg, data):
        suppress = False
        try:
            suppress = self.handle(msg, data.vkCode, data.scanCode)
        except Exception:  # noqa: BLE001 - an exception here would stop the listener
            log.exception("hotkey handler failed")
        if suppress:
            self._listener.suppress_event()  # raises; the key never reaches other apps
        return False  # pynput's own callbacks are unused

    def _mouse_filter(self, listener, msg, data):
        if msg != WM_XBUTTONDOWN and msg != WM_XBUTTONUP:
            return False  # moves, clicks and wheel: nothing to do, and keep this path cheap
        suppress = False
        try:
            vk = VK_XBUTTON1 if (data.mouseData >> 16) == 1 else VK_XBUTTON2
            suppress = self.handle(0x100 if msg == WM_XBUTTONDOWN else 0x101, vk)
        except Exception:  # noqa: BLE001
            log.exception("mouse hotkey handler failed")
        if suppress:
            listener.suppress_event()  # e.g. keeps the browser from going Back
        return False

    def handle(self, msg: int, vk: int, scan: int = 0) -> bool:
        """Process one low-level key or side-button event. Returns True to swallow it."""
        with self._lock:
            return self._handle(msg, vk, scan)

    def _handle(self, msg: int, vk: int, scan: int) -> bool:
        if vk == DUMMY_VK or (vk == VK_LCTRL and scan == ALTGR_FAKE_CTRL_SCAN):
            return False
        down = msg in (0x100, 0x104)  # WM_KEYDOWN, WM_SYSKEYDOWN
        if self._capture is not None:
            return self._capture_event(vk, down)
        return self._key_down(vk) if down else self._key_up(vk)

    def _prune(self, current: int) -> None:
        # A release can be missed (e.g. Win+L); drop keys Windows no longer reports as held.
        for v in list(self._down):
            if v != current and v not in self._suppressed and not _physically_down(v):
                self._down.discard(v)

    def _key_down(self, vk: int) -> bool:
        if vk in self._down:
            return vk in self._suppressed  # auto-repeat
        self._prune(vk)
        self._down.add(vk)
        if not self.enabled:
            return False
        hk = self.hotkey
        if hk.involves(vk):
            if not hk.matches(self._down):
                return False  # combination still being pressed
            suppress = vk not in MODIFIERS
            if suppress:
                self._suppressed.add(vk)
            if hk.masks_menu:
                threading.Thread(target=_tap_dummy, daemon=True).start()
            if self._locked:
                self._locked = self._recording = False
                self._swallow = True
                self.on_stop()
            elif not self._recording:
                self._pressed_at = time.monotonic()
                self._recording = True
                self.on_start()
            return suppress
        if vk == VK_ESC and self._recording:
            self._recording = self._locked = False
            self.on_cancel(False)
        elif self._recording and not self._locked:
            self._recording = False
            self.on_cancel(True)
        return False

    def _key_up(self, vk: int) -> bool:
        self._down.discard(vk)
        suppress = vk in self._suppressed
        self._suppressed.discard(vk)
        if not self.hotkey.involves(vk):
            return suppress
        if self._swallow:
            self._swallow = self.is_down
            return suppress
        if not self._recording or self._locked:
            return suppress
        now = time.monotonic()
        if now - self._pressed_at < TAP_MAX:
            if now - self._last_tap < DOUBLE_TAP_WINDOW:
                self._locked = True
                self._last_tap = 0.0
                self.on_lock()
            else:
                self._last_tap = now
                self._recording = False
                self.on_cancel(True)
            return suppress
        self._recording = False
        self.on_stop()
        return suppress
