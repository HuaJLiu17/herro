"""Insert text at the cursor of the focused app via the clipboard and Ctrl+V."""
from __future__ import annotations

import ctypes
import logging
from ctypes import wintypes
from pathlib import Path

from pynput.keyboard import Controller, Key, KeyCode
from PySide6.QtCore import QByteArray, QMimeData, QTimer
from PySide6.QtGui import QGuiApplication

log = logging.getLogger("herro.inject")
_kb = Controller()
_V = KeyCode.from_vk(0x56)
# Keeps dictated text out of Windows clipboard history (Win+V) and cloud clipboard.
_EXCLUDE = 'application/x-qt-windows-mime;value="ExcludeClipboardContentFromMonitorProcessing"'

_user32 = ctypes.windll.user32
_kernel32 = ctypes.windll.kernel32


def foreground_app() -> str:
    """Executable name of the focused window, e.g. 'notepad'."""
    try:
        hwnd = _user32.GetForegroundWindow()
        pid = wintypes.DWORD()
        _user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        handle = _kernel32.OpenProcess(0x1000, False, pid.value)  # PROCESS_QUERY_LIMITED_INFORMATION
        if not handle:
            return ""
        try:
            buf = ctypes.create_unicode_buffer(1024)
            size = wintypes.DWORD(len(buf))
            if _kernel32.QueryFullProcessImageNameW(handle, 0, buf, ctypes.byref(size)):
                return Path(buf.value).stem
        finally:
            _kernel32.CloseHandle(handle)
    except OSError:
        pass
    return ""


def _copy(md: QMimeData | None) -> QMimeData | None:
    if md is None:
        return None
    if md.hasFormat(_EXCLUDE):
        return None  # our own last dictation, not something the user copied
    clone = QMimeData()
    for fmt in md.formats():
        try:
            clone.setData(fmt, md.data(fmt))
        except Exception:
            pass
    return clone


def _send_ctrl_v() -> None:
    with _kb.pressed(Key.ctrl):
        _kb.press(_V)
        _kb.release(_V)


def caret_to_end() -> None:
    """Ctrl+End: collapse a selection and put the caret at the end of the field."""
    _send_ctrl_end()


def _send_ctrl_end() -> None:
    with _kb.pressed(Key.ctrl):
        _kb.press(Key.end)
        _kb.release(Key.end)


_saved_clipboard: QMimeData | None = None
_paste_gen: int = 0


def paste(text: str, restore_clipboard: bool = True, caret_to_end: bool = False) -> None:
    """Must be called on the Qt main thread.

    caret_to_end: Herro just focused this field itself, so move the caret to the end first; a newly
    focused field often has all its text selected, and pasting would replace it.
    """
    global _saved_clipboard, _paste_gen
    if caret_to_end:
        _send_ctrl_end()
    clipboard = QGuiApplication.clipboard()
    _paste_gen += 1
    gen = _paste_gen
    if restore_clipboard:
        fresh = _copy(clipboard.mimeData())
        if fresh is not None:
            _saved_clipboard = fresh
    else:
        _saved_clipboard = None
    md = QMimeData()
    md.setText(text)
    md.setData(_EXCLUDE, QByteArray())
    clipboard.setMimeData(md)
    QTimer.singleShot(60 if caret_to_end else 40, _send_ctrl_v)
    if _saved_clipboard is not None:

        def restore():
            global _saved_clipboard
            # If another dictation pasted since this timer was scheduled, let the latest timer restore.
            if gen != _paste_gen:
                return
            saved, _saved_clipboard = _saved_clipboard, None
            # Only restore if the clipboard still holds the text we put there.
            # If the user copied something new in the meantime, don't clobber it.
            if saved is None or clipboard.text() != text:
                return
            if saved.formats():
                clipboard.setMimeData(saved)
            else:
                clipboard.clear()

        QTimer.singleShot(600, restore)

