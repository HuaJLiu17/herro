"""Runs the global keyboard/mouse hooks in their own small process.

Windows makes every keystroke wait for each low-level hook. Inside the main app the hook
shares Python's GIL with model loading and UI work, which can stall it for seconds, and a
stalled hook can make Windows drop a key release (a "stuck" Win or Ctrl key). This helper
does nothing but run the hooks, so it always answers immediately.

Protocol: JSON lines. The app writes commands to stdin; the helper writes events to stdout.
The helper exits when stdin closes, so it never outlives the app.
"""
from __future__ import annotations

import ctypes
import json
import logging
import os
import queue
import subprocess
import sys
import threading
import time
from collections.abc import Callable
from pathlib import Path

from .hotkey import (
    DEFAULT_HOTKEY, DUMMY_VK, VK_LALT, VK_LCTRL, VK_LSHIFT, VK_LWIN, VK_RALT, VK_RCTRL, VK_RSHIFT, VK_RWIN,
    Hotkey, HotkeyListener, _physically_down,
)

log = logging.getLogger("herro.hotkey_host")

HEAL_KEYS = (VK_LWIN, VK_RWIN, VK_LCTRL, VK_RCTRL, VK_LALT, VK_RALT, VK_LSHIFT, VK_RSHIFT)
EXTENDED_KEYS = {VK_RCTRL, VK_RALT, VK_LWIN, VK_RWIN}
HEAL_AFTER = 1.0  # seconds Windows may disagree with the last release we saw before we fix it
KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP = 0x1, 0x2


class HostListener(HotkeyListener):
    """HotkeyListener that also remembers the last press/release seen for every key."""

    def __init__(self, *args, on_held: Callable[[bool], None], **kwargs):
        self.last_event: dict[int, tuple[bool, float]] = {}
        self._on_held = on_held
        self._held = False
        super().__init__(*args, **kwargs)

    def handle(self, msg: int, vk: int, scan: int = 0) -> bool:
        if vk != DUMMY_VK:
            self.last_event[vk] = (msg in (0x100, 0x104), time.monotonic())
        result = super().handle(msg, vk, scan)
        held = self.is_down
        if held != self._held:
            self._held = held
            self._on_held(held)
        return result


def heal_stuck_modifiers(listener: HostListener, healed: dict[int, float]) -> list[int]:
    """Release modifiers Windows still thinks are down although we saw them released."""
    now = time.monotonic()
    fixed = []
    for vk in HEAL_KEYS:
        seen = listener.last_event.get(vk)
        if not seen or seen[0] or now - seen[1] < HEAL_AFTER or now - healed.get(vk, 0) < 5:
            continue
        if _physically_down(vk):
            user32 = ctypes.windll.user32
            flags = KEYEVENTF_KEYUP | (KEYEVENTF_EXTENDEDKEY if vk in EXTENDED_KEYS else 0)
            user32.keybd_event(vk, user32.MapVirtualKeyW(vk, 0), flags, 0)
            healed[vk] = now
            fixed.append(vk)
    return fixed


def main() -> int:
    from .config import APP_DIR

    logging.basicConfig(
        filename=APP_DIR / "hotkey-host.log", level=logging.INFO,
        format="%(asctime)s %(levelname)s %(name)s: %(message)s",
    )
    kernel32 = ctypes.windll.kernel32
    kernel32.GetCurrentProcess.restype = ctypes.c_void_p  # a 64-bit handle; the default int would truncate it
    kernel32.SetPriorityClass.argtypes = (ctypes.c_void_p, ctypes.c_uint32)
    if not kernel32.SetPriorityClass(kernel32.GetCurrentProcess(), 0x8000):  # ABOVE_NORMAL_PRIORITY_CLASS
        log.warning("could not raise priority")

    out: queue.Queue = queue.Queue()

    def writer():
        # A separate writer keeps the hook callbacks from ever blocking on the pipe.
        while (msg := out.get()) is not None:
            try:
                sys.stdout.write(json.dumps(msg) + "\n")
                sys.stdout.flush()
            except (OSError, ValueError):
                return

    threading.Thread(target=writer, daemon=True).start()

    def emit(**msg):
        out.put(msg)

    listener = HostListener(
        DEFAULT_HOTKEY,
        lambda: emit(ev="start"),
        lambda: emit(ev="stop"),
        lambda quiet: emit(ev="cancel", quiet=quiet),
        lambda: emit(ev="lock"),
        on_held=lambda held: emit(ev="held", value=held),
    )
    listener.start()

    stopping = threading.Event()

    def healer():
        healed: dict[int, float] = {}
        while not stopping.wait(0.25):
            try:
                for vk in heal_stuck_modifiers(listener, healed):
                    log.warning("released stuck key %#04x", vk)
                    emit(ev="healed", vk=vk)
            except Exception:  # noqa: BLE001
                log.exception("stuck-key check failed")

    threading.Thread(target=healer, daemon=True).start()
    emit(ev="ready", pid=os.getpid())
    log.info("hotkey host started")

    for line in sys.stdin:
        try:
            cmd = json.loads(line)
            name = cmd.get("cmd")
            if name == "hotkey":
                with listener._lock:
                    listener.set_hotkey(cmd["spec"])
            elif name == "enabled":
                listener.enabled = bool(cmd["value"])
            elif name == "reset":
                with listener._lock:
                    listener.reset()
            elif name == "capture":
                with listener._lock:
                    listener.capture(lambda keys, done: emit(ev="capture", keys=list(keys), done=done))
            elif name == "cancel_capture":
                with listener._lock:
                    listener.cancel_capture()
            elif name == "quit":
                break
        except Exception:  # noqa: BLE001
            log.exception("bad command %r", line)

    stopping.set()
    listener.stop()
    out.put(None)
    log.info("hotkey host stopped")
    return 0


class HotkeyClient:
    """Drop-in for HotkeyListener that runs the hooks in the helper process."""

    MAX_RESTARTS = 5

    def __init__(
        self,
        spec: str,
        on_start: Callable[[], None],
        on_stop: Callable[[], None],
        on_cancel: Callable[[bool], None],
        on_lock: Callable[[], None],
        on_status: Callable[[str], None] | None = None,
    ):
        self.on_start, self.on_stop, self.on_cancel, self.on_lock = on_start, on_stop, on_cancel, on_lock
        self.on_status = on_status
        self.hotkey = Hotkey.parse(spec)
        self._enabled = True
        self._down = False
        self._recording_active = False
        self._capture_cb: Callable[[tuple[int, ...], bool], None] | None = None
        self._proc: subprocess.Popen | None = None
        self._send_lock = threading.Lock()
        self._quitting = False
        self._crashes: list[float] = []

    # --- same interface as HotkeyListener ---------------------------------------
    @property
    def enabled(self) -> bool:
        return self._enabled

    @enabled.setter
    def enabled(self, value: bool) -> None:
        self._enabled = value
        self._send(cmd="enabled", value=value)

    @property
    def is_down(self) -> bool:
        return self._down

    def set_hotkey(self, spec: str) -> None:
        self.hotkey = Hotkey.parse(spec)
        self._send(cmd="hotkey", spec=str(self.hotkey))

    def reset(self) -> None:
        self._recording_active = False
        self._send(cmd="reset")

    def capture(self, callback: Callable[[tuple[int, ...], bool], None]) -> None:
        self._capture_cb = callback
        self._send(cmd="capture")

    def cancel_capture(self) -> None:
        self._capture_cb = None
        self._send(cmd="cancel_capture")

    def start(self) -> None:
        self._spawn()

    def stop(self) -> None:
        self._quitting = True
        proc = self._proc
        if proc is None:
            return
        self._send(cmd="quit")
        try:
            proc.stdin.close()
            proc.wait(timeout=2)
        except (OSError, subprocess.TimeoutExpired):
            # In a venv, proc is the launcher; the real host with the keyboard hook is its child,
            # so kill the whole tree rather than leaving a hook installed.
            subprocess.run(["taskkill", "/F", "/T", "/PID", str(proc.pid)], capture_output=True, check=False)
            proc.kill()

    # --- process management -----------------------------------------------------
    def _spawn(self) -> None:
        flags = subprocess.CREATE_NO_WINDOW | 0x00008000  # ABOVE_NORMAL_PRIORITY_CLASS
        stderr = open(Path(os.environ.get("APPDATA", Path.home())) / "Herro" / "hotkey-host.err", "a")  # noqa: SIM115
        self._proc = subprocess.Popen(
            [sys.executable, "-m", "herro.hotkey_host"],
            cwd=Path(__file__).resolve().parent.parent,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr,
            text=True, encoding="utf-8", bufsize=1, creationflags=flags,
        )
        stderr.close()
        self._send(cmd="hotkey", spec=str(self.hotkey))
        if not self._enabled:
            self._send(cmd="enabled", value=False)
        threading.Thread(target=self._read, args=(self._proc,), name="herro-hotkey-reader", daemon=True).start()

    def _send(self, **msg) -> None:
        proc = self._proc
        if proc is None or proc.stdin is None:
            return
        with self._send_lock:
            try:
                proc.stdin.write(json.dumps(msg) + "\n")
                proc.stdin.flush()
            except (OSError, ValueError):
                pass

    def _read(self, proc: subprocess.Popen) -> None:
        for line in proc.stdout:
            try:
                self._dispatch(json.loads(line))
            except Exception:  # noqa: BLE001
                log.exception("bad hotkey event %r", line)
        proc.wait()
        self._down = False
        was_recording, self._recording_active = self._recording_active, False
        if self._quitting or proc is not self._proc:
            return
        if was_recording:
            self.on_cancel(True)
        now = time.monotonic()
        self._crashes = [t for t in self._crashes if now - t < 120] + [now]
        log.error("hotkey helper exited with %s", proc.returncode)
        if len(self._crashes) <= self.MAX_RESTARTS:
            delay = min(16, 2 ** (len(self._crashes) - 1))
            time.sleep(delay)
            if not self._quitting:
                self._spawn()
        else:
            log.error("hotkey helper keeps exiting; giving up")
            if self.on_status:
                self.on_status("Hotkey helper stopped — restart Herro")

    def _dispatch(self, msg: dict) -> None:
        ev = msg.get("ev")
        if ev == "start":
            self._recording_active = True
            self.on_start()
        elif ev == "stop":
            self._recording_active = False
            self.on_stop()
        elif ev == "cancel":
            self._recording_active = False
            self.on_cancel(msg["quiet"])
        elif ev == "lock":
            self.on_lock()
        elif ev == "held":
            self._down = msg["value"]
        elif ev == "capture":
            cb = self._capture_cb
            if msg["done"]:
                self._capture_cb = None
            if cb:
                cb(tuple(msg["keys"]), msg["done"])
        elif ev == "healed":
            log.warning("hotkey helper released a stuck key %#04x", msg["vk"])
        elif ev == "ready":
            log.info("hotkey helper running (pid %s)", msg.get("pid"))


if __name__ == "__main__":
    sys.exit(main())

