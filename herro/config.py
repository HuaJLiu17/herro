"""Paths and user settings."""
from __future__ import annotations

import json
import logging
import os
import sys
from dataclasses import asdict, dataclass, field, fields
from pathlib import Path

APP_NAME = "Herro"
APP_DIR = Path(os.environ["HERRO_PROFILE"]) if os.environ.get("HERRO_PROFILE") else Path(os.environ.get("APPDATA", Path.home())) / APP_NAME
APP_DIR.mkdir(parents=True, exist_ok=True)
DB_PATH = APP_DIR / "herro.db"
SETTINGS_PATH = APP_DIR / "settings.json"
LOG_PATH = APP_DIR / "herro.log"

DEVICES = {"gpu": "GPU (CPU if unavailable)", "cpu": "CPU"}
SPEECH_MODELS = {"bark_pro": "Bark 3.0 Pro (English)", "bark_pro_int8": "Bark 3.0 Pro INT8 (CPU, lower RAM)", "whisper_turbo": "Whisper Turbo (multilingual)"}

log = logging.getLogger("herro")


@dataclass
class Settings:
    appearance: str = "system"
    hotkey: str = "163"  # virtual-key codes joined by "+"; 163 = Right Ctrl
    device: str = "gpu"
    speech_model: str = "bark_pro"
    speech_language: str = "auto"
    ai_editing: bool = False  # legacy preference; writing models have been removed
    ai_context: bool = True
    writing_style: str = "natural"
    writing_instructions: str = ""
    writing_sample: str = ""
    app_styles: dict[str, str] = field(default_factory=dict)
    custom_transforms: dict[str, str] = field(default_factory=dict)
    command_hotkey: str = ""  # retired AI voice-edit shortcut
    ai_timeout: float = 18
    auto_paste: bool = True
    learn_corrections: bool = True
    learning_countdown: int = 10
    richer_context: bool = True
    preload_rewriter: bool = False
    writer_idle_minutes: int = 10
    writer_gpu_gb: float = 10
    quick_shortcuts: dict[str, str] = field(default_factory=lambda: {
        'restore': '17+18+8'})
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
        if s.appearance not in ("system", "light", "dark"):
            s.appearance = "system"
        from .hotkey import Hotkey

        try:
            s.hotkey = str(Hotkey.parse(s.hotkey))  # also migrates old names like "right_ctrl"
        except ValueError:
            s.hotkey = cls.hotkey
        if s.device not in DEVICES:
            s.device = cls.device
        if s.speech_model not in SPEECH_MODELS:
            s.speech_model = cls.speech_model
        if not isinstance(s.speech_language, str) or not s.speech_language.isalpha() or len(s.speech_language) > 4:
            s.speech_language = "auto"
        s.speech_language = s.speech_language.lower()
        from .writing import STYLES

        if not isinstance(s.writing_style, str) or s.writing_style not in STYLES:
            s.writing_style = cls.writing_style
        for name in ("writing_instructions", "writing_sample"):
            if not isinstance(getattr(s, name), str):
                setattr(s, name, "")
        if not isinstance(s.app_styles, dict):
            s.app_styles = {}
        s.app_styles = {k.casefold(): v for k, v in s.app_styles.items()
                        if isinstance(k, str) and isinstance(v, str) and v in STYLES}
        if not isinstance(s.custom_transforms, dict):
            s.custom_transforms = {}
        s.custom_transforms = {k[:80]: v[:2000] for k, v in s.custom_transforms.items()
                               if isinstance(k, str) and isinstance(v, str) and k.strip() and v.strip()}
        try:
            s.command_hotkey = str(Hotkey.parse(s.command_hotkey)) if s.command_hotkey else ""
        except (ValueError, TypeError, AttributeError):
            s.command_hotkey = cls.command_hotkey
        if s.command_hotkey and Hotkey.parse(s.command_hotkey).keys == Hotkey.parse(s.hotkey).keys:
            s.command_hotkey = ""  # never let two listeners claim the same shortcut
        if not isinstance(s.ai_timeout, (int, float)) or isinstance(s.ai_timeout, bool):
            s.ai_timeout = cls.ai_timeout
        s.ai_timeout = min(45, max(3, s.ai_timeout))
        for name in ("ai_editing", "ai_context", "auto_paste", "learn_corrections", "richer_context", "preload_rewriter"):
            if not isinstance(getattr(s, name), bool):
                setattr(s, name, getattr(cls, name))
        for name, low, high in [('learning_countdown', 5, 60), ('writer_idle_minutes', 1, 120), ('writer_gpu_gb', 0, 16)]:
            value = getattr(s, name)
            setattr(s, name, min(high, max(low, value)) if type(value) in (int, float) else getattr(cls, name))
        # Retired AI tools cannot claim shortcuts or preload from an older profile.
        s.ai_editing = False
        s.preload_rewriter = False
        s.command_hotkey = ""
        bindings = s.quick_shortcuts if isinstance(s.quick_shortcuts, dict) else {}
        bindings = {key: value for key, value in bindings.items() if key == 'restore'}
        seen = {Hotkey.parse(s.hotkey).keys, Hotkey.parse(s.command_hotkey).keys if s.command_hotkey else ()}
        s.quick_shortcuts = {}
        for action, spec in bindings.items():
            try:
                key = Hotkey.parse(spec) if spec else None
                if isinstance(action, str) and (key is None or key.keys not in seen):
                    s.quick_shortcuts[action] = str(key) if key else ''
                    if key:
                        seen.add(key.keys)
            except (ValueError, TypeError, AttributeError):
                continue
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
