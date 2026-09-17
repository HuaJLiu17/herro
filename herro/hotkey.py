"""Global push-to-talk hotkey.

Hold the key to dictate; release to transcribe. Double-tap to dictate hands-free,
then press once more to finish. Esc cancels. Pressing another key while the
hotkey is held is treated as a shortcut and cancels the dictation.
"""
from __future__ import annotations

import logging
import time
from collections.abc import Callable

from pynput import keyboard

K = keyboard.Key
HOTKEY_KEYS = {
    "right_ctrl": {K.ctrl_r},
    "right_alt": {K.alt_r, K.alt_gr},
    "f9": {K.f9},
    "scroll_lock": {K.scroll_lock},
    "pause": {K.pause},
}
TAP_MAX = 0.3  # a press shorter than this is a tap, not a dictation
DOUBLE_TAP_WINDOW = 0.6  # two taps within this window lock hands-free mode

log = logging.getLogger("herro.hotkey")


class HotkeyListener:
    def __init__(
        self,
        hotkey: str,
        on_start: Callable[[], None],
        on_stop: Callable[[], None],
        on_cancel: Callable[[bool], None],
        on_lock: Callable[[], None],
    ):
        self.on_start, self.on_stop, self.on_cancel, self.on_lock = on_start, on_stop, on_cancel, on_lock
        self.enabled = True
        self.set_hotkey(hotkey)
        self._listener = keyboard.Listener(on_press=self._safe(self._press), on_release=self._safe(self._release))

    def set_hotkey(self, name: str) -> None:
        self.name = name
        self._keys = HOTKEY_KEYS[name]
        self._down = False
        self._recording = False
        self._locked = False
        self._swallow_release = False
        self._pressed_at = 0.0
        self._last_tap = 0.0

    @property
    def is_down(self) -> bool:
        return self._down

    def start(self) -> None:
        self._listener.start()

    def stop(self) -> None:
        self._listener.stop()

    def reset(self) -> None:
        """Forget any in-progress dictation (e.g. after an error)."""
        self._recording = self._locked = False

    @staticmethod
    def _safe(fn):
        def wrapper(key):
            try:
                fn(key)
            except Exception:  # noqa: BLE001 - an exception would kill the hook thread
                log.exception("hotkey handler failed")

        return wrapper

    def _press(self, key) -> None:
        if key in self._keys:
            if self._down:
                return  # auto-repeat
            self._down = True
            if not self.enabled:
                return
            if self._locked:
                self._locked = self._recording = False
                self._swallow_release = True
                self.on_stop()
                return
            self._pressed_at = time.monotonic()
            self._recording = True
            self.on_start()
        elif key == K.esc and self._recording:
            self._recording = self._locked = False
            self.on_cancel(False)
        elif self._down and self._recording and not self._locked:
            # AltGr also reports a left-ctrl press; that is not a shortcut.
            if self.name == "right_alt" and key in (K.ctrl_l, K.ctrl):
                return
            self._recording = False
            self.on_cancel(True)

    def _release(self, key) -> None:
        if key not in self._keys:
            return
        self._down = False
        if self._swallow_release:
            self._swallow_release = False
            return
        if not self._recording or self._locked:
            return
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
            return
        self._recording = False
        self.on_stop()
