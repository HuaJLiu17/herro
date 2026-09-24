"""Paths and user settings."""
from __future__ import annotations

import json
import logging
import os
import sys
from dataclasses import asdict, dataclass, fields
from pathlib import Path

APP_NAME = "Herro"
APP_DIR = Path(os.environ.get("APPDATA", Path.home())) / APP_NAME
APP_DIR.mkdir(parents=True, exist_ok=True)
DB_PATH = APP_DIR / "herro.db"
SETTINGS_PATH = APP_DIR / "settings.json"
LOG_PATH = APP_DIR / "herro.log"

DEVICES = {"gpu": "GPU (DirectML)", "cpu": "CPU (int8)"}

log = logging.getLogger("herro")


@dataclass
class Settings:
    hotkey: str = "163"  # virtual-key codes joined by "+"; 163 = Right Ctrl
    device: str = "gpu"
    microphone: str = ""  # empty = Windows default input
    remove_fillers: bool = True
    trailing_space: bool = True
    sounds: bool = True
    restore_clipboard: bool = True
    keep_mic_warm: bool = True  # hold the mic open for a minute after a dictation (no clipped first word)
    mute_audio: bool = True  # mute other apps while dictating
    match_context: bool = True  # fit capitals/punctuation/spacing to the surrounding text
    smart_target: bool = True  # paste into the field nearest the pointer if you're not typing in one
    launch_at_login: bool = False

    @classmethod
    def load(cls) -> "Settings":
        try:
            data = json.loads(SETTINGS_PATH.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return cls()
        known = {f.name for f in fields(cls)}
        s = cls(**{k: v for k, v in data.items() if k in known})
        from .hotkey import Hotkey

        try:
            s.hotkey = str(Hotkey.parse(s.hotkey))  # also migrates old names like "right_ctrl"
        except ValueError:
            s.hotkey = cls.hotkey
        if s.device not in DEVICES:
            s.device = cls.device
        return s

    def save(self) -> None:
        SETTINGS_PATH.write_text(json.dumps(asdict(self), indent=2), encoding="utf-8")


CRASH_LOG = APP_DIR / "crash.log"


def setup_crash_reporting() -> None:
    """Record where Herro dies: native crashes dump every thread's stack to crash.log, and
    uncaught Python errors in any thread go to herro.log."""
    import datetime as dt
    import faulthandler
    import threading

    stream = open(CRASH_LOG, "a", encoding="utf-8", buffering=1)  # noqa: SIM115 - kept open for the process lifetime
    stream.write(f"\n=== Herro pid {os.getpid()} started {dt.datetime.now():%Y-%m-%d %H:%M:%S} ===\n")
    faulthandler.enable(stream, all_threads=True)
    setup_crash_reporting.stream = stream  # keep a reference so the file stays open

    def log_uncaught(exc_type, exc, tb):
        log.critical("uncaught exception", exc_info=(exc_type, exc, tb))

    sys.excepthook = log_uncaught
    threading.excepthook = lambda args: log.critical(
        "uncaught exception in thread %s", args.thread.name if args.thread else "?",
        exc_info=(args.exc_type, args.exc_value, args.exc_traceback),
    )

    try:
        from comtypes._post_coinit.unknwn import _compointer_base
        orig_del = _compointer_base.__del__

        def safe_del(self, *args, **kwargs):
            try:
                orig_del(self, *args, **kwargs)
            except (Exception, OSError):
                pass

        _compointer_base.__del__ = safe_del
    except Exception:
        pass


def setup_logging() -> None:
    from logging.handlers import RotatingFileHandler

    handler = RotatingFileHandler(LOG_PATH, maxBytes=1_000_000, backupCount=2, encoding="utf-8")
    handler.setFormatter(logging.Formatter("%(asctime)s %(levelname)s %(name)s: %(message)s"))
    root = logging.getLogger()
    root.setLevel(logging.DEBUG if os.environ.get("HERRO_DEBUG") else logging.INFO)
    root.addHandler(handler)
    logging.getLogger("comtypes").setLevel(logging.WARNING)
    # pythonw has no console; libraries that print progress bars need somewhere to write.
    if sys.stdout is None or sys.stderr is None:
        stream = open(APP_DIR / "console.log", "a", encoding="utf-8", buffering=1)  # noqa: SIM115
        sys.stdout = sys.stdout or stream
        sys.stderr = sys.stderr or stream
    else:
        for stream in (sys.stdout, sys.stderr):
            if hasattr(stream, "reconfigure"):
                stream.reconfigure(errors="replace")
        root.addHandler(logging.StreamHandler())


def set_launch_at_login(enabled: bool) -> None:
    import winreg

    key_path = r"Software\Microsoft\Windows\CurrentVersion\Run"
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key_path, 0, winreg.KEY_SET_VALUE) as key:
        if enabled:
            exe = Path(sys.executable)
            pythonw = exe.with_name("pythonw.exe") if exe.name.lower() == "python.exe" else exe
            script = Path(__file__).resolve().parent.parent / "Herro.pyw"
            winreg.SetValueEx(key, APP_NAME, 0, winreg.REG_SZ, f'"{pythonw}" "{script}" --background')
        else:
            try:
                winreg.DeleteValue(key, APP_NAME)
            except FileNotFoundError:
                pass
