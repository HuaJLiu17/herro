"""Decide which text field a dictation should go to.

1. If the app you're working in (the foreground window on the monitor under the mouse pointer)
   already has a text field focused, use it.
2. Otherwise look at the window under the pointer (or, over the desktop/taskbar, the top window
   on that monitor), find its editable text fields with UI Automation, and use the one closest
   to the pointer. Focus it, and put the caret at the end so existing text isn't replaced.

UI Automation runs on one dedicated MTA thread (it must not run on the Qt UI thread).
"""
from __future__ import annotations

import ctypes
import logging
import math
import queue
import sys
import threading
import time
from concurrent.futures import Future
from ctypes import wintypes
from dataclasses import dataclass
from pathlib import Path

from .context import Surroundings, fit

log = logging.getLogger("herro.target")
CONTEXT_BEFORE, CONTEXT_AFTER = 300, 80  # characters read around the caret

SHELL_CLASSES = {
    "Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd", "NotifyIconOverflowWindow",
    "Windows.UI.Core.CoreWindow", "XamlExplorerHostIslandWindow", "TopLevelWindowForOverflowXamlIsland",
}
FIND_TIMEOUT_MS = 1500


# --- Win32 --------------------------------------------------------------------
class POINT(ctypes.Structure):
    _fields_ = [("x", ctypes.c_long), ("y", ctypes.c_long)]


user32 = ctypes.WinDLL("user32", use_last_error=True)
kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
dwmapi = ctypes.WinDLL("dwmapi")
HWND, HMON = wintypes.HWND, wintypes.HANDLE
for name, args, res in [
    ("WindowFromPoint", [POINT], HWND),
    ("GetAncestor", [HWND, wintypes.UINT], HWND),
    ("MonitorFromPoint", [POINT, wintypes.DWORD], HMON),
    ("MonitorFromWindow", [HWND, wintypes.DWORD], HMON),
    ("GetForegroundWindow", [], HWND),
    ("SetForegroundWindow", [HWND], wintypes.BOOL),
    ("IsWindowVisible", [HWND], wintypes.BOOL),
    ("IsIconic", [HWND], wintypes.BOOL),
    ("GetClassNameW", [HWND, wintypes.LPWSTR, ctypes.c_int], ctypes.c_int),
    ("GetWindowRect", [HWND, ctypes.POINTER(wintypes.RECT)], wintypes.BOOL),
    ("GetWindowLongW", [HWND, ctypes.c_int], ctypes.c_long),
    ("GetWindowTextLengthW", [HWND], ctypes.c_int),
    ("GetWindowThreadProcessId", [HWND, ctypes.POINTER(wintypes.DWORD)], wintypes.DWORD),
    ("GetCursorPos", [ctypes.POINTER(POINT)], wintypes.BOOL),
    ("SetCursorPos", [ctypes.c_int, ctypes.c_int], wintypes.BOOL),
    ("keybd_event", [wintypes.BYTE, wintypes.BYTE, wintypes.DWORD, ctypes.c_void_p], None),
    ("mouse_event", [wintypes.DWORD, wintypes.DWORD, wintypes.DWORD, wintypes.DWORD, ctypes.c_void_p], None),
]:
    fn = getattr(user32, name)
    fn.argtypes, fn.restype = args, res
EnumWindowsProc = ctypes.WINFUNCTYPE(wintypes.BOOL, HWND, wintypes.LPARAM)
user32.EnumWindows.argtypes = [EnumWindowsProc, wintypes.LPARAM]
dwmapi.DwmGetWindowAttribute.argtypes = [HWND, wintypes.DWORD, ctypes.c_void_p, wintypes.DWORD]
kernel32.OpenProcess.restype = wintypes.HANDLE
kernel32.QueryFullProcessImageNameW.argtypes = [wintypes.HANDLE, wintypes.DWORD, wintypes.LPWSTR,
                                                ctypes.POINTER(wintypes.DWORD)]
kernel32.CloseHandle.argtypes = [wintypes.HANDLE]

GA_ROOT, MONITOR_DEFAULTTONEAREST, GWL_EXSTYLE, WS_EX_TOOLWINDOW, DWMWA_CLOAKED = 2, 2, -20, 0x80, 14
MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP = 0x2, 0x4


def cursor_pos() -> tuple[int, int]:
    pt = POINT()
    user32.GetCursorPos(ctypes.byref(pt))
    return pt.x, pt.y


def _class_name(hwnd) -> str:
    buf = ctypes.create_unicode_buffer(128)
    user32.GetClassNameW(hwnd, buf, 128)
    return buf.value


def _cloaked(hwnd) -> bool:
    value = ctypes.c_int(0)
    dwmapi.DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, ctypes.byref(value), ctypes.sizeof(value))
    return value.value != 0


def process_name(hwnd) -> str:
    pid = wintypes.DWORD()
    user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    handle = kernel32.OpenProcess(0x1000, False, pid.value)
    if not handle:
        return ""
    try:
        buf = ctypes.create_unicode_buffer(1024)
        size = wintypes.DWORD(len(buf))
        if kernel32.QueryFullProcessImageNameW(handle, 0, buf, ctypes.byref(size)):
            return Path(buf.value).stem
    finally:
        kernel32.CloseHandle(handle)
    return ""


def is_app_window(hwnd) -> bool:
    """A normal, visible top-level window the user could be typing into."""
    if not hwnd or not user32.IsWindowVisible(hwnd) or user32.IsIconic(hwnd) or _cloaked(hwnd):
        return False
    if _class_name(hwnd) in SHELL_CLASSES:
        return False
    if user32.GetWindowLongW(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW:
        return False
    return user32.GetWindowTextLengthW(hwnd) > 0


def root_window_at(x: int, y: int) -> int:
    hwnd = user32.WindowFromPoint(POINT(x, y))
    return (user32.GetAncestor(hwnd, GA_ROOT) or 0) if hwnd else 0


def monitor_at(x: int, y: int) -> int:
    return user32.MonitorFromPoint(POINT(x, y), MONITOR_DEFAULTTONEAREST) or 0


def monitor_of(hwnd) -> int:
    if not hwnd:
        return 0
    return user32.MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) or 0


def top_window_on_monitor(monitor: int) -> int:
    found = []

    def visit(hwnd, _):
        if is_app_window(hwnd) and monitor_of(hwnd) == monitor:
            found.append(hwnd)
            return False  # EnumWindows walks top to bottom; the first match is the topmost
        return True

    user32.EnumWindows(EnumWindowsProc(visit), 0)
    return found[0] if found else 0


# --- choosing among fields ----------------------------------------------------------
@dataclass
class Field:
    rect: tuple[int, int, int, int]  # left, top, width, height

    @property
    def center(self) -> tuple[int, int]:
        left, top, w, h = self.rect
        return int(left + w / 2), int(top + h / 2)



def distance(rect: tuple[int, int, int, int], x: int, y: int) -> float:
    """Distance from a point to the nearest edge of a rectangle (0 inside it)."""
    left, top, w, h = rect
    dx = max(left - x, 0, x - (left + w))
    dy = max(top - y, 0, y - (top + h))
    return math.hypot(dx, dy)


def nearest(fields: list[Field], x: int, y: int) -> Field | None:
    """Closest field to the point; among fields containing it, the smallest (the innermost)."""
    if not fields:
        return None
    return min(fields, key=lambda f: (distance(f.rect, x, y), f.rect[2] * f.rect[3]))


def is_editable(control_type: int, focusable: bool, has_value: bool, read_only: bool, has_text: bool,
                framework: str, rect) -> bool:
    edit, document, combo = 50004, 50030, 50003
    if not focusable or not rect or rect[2] < 4 or rect[3] < 4:
        return False
    if control_type == combo:
        # Modern chat inputs, search bars, autocomplete prompt boxes (read-only dropdowns are excluded)
        return (has_value or has_text) and not read_only
    if control_type not in (edit, document):
        # Buttons and the like can expose a writable Value; only count custom editors that also have text.
        return has_text and has_value and not read_only
    if has_value:
        return not read_only  # web page bodies are read-only documents
    if control_type == edit:
        return True
    # Rich documents without a Value pattern (e.g. Word); browsers always expose Value.
    return control_type == document and has_text and framework not in ("Chrome", "Gecko")


# --- the resolver ---------------------------------------------------------------------
@dataclass
class Target:
    hwnd: int
    app: str
    reason: str
    keep_focus: bool = False
    text_field: Field | None = None
    focus_id: tuple = ()  # runtime id of the element focused when dictation began
    point: tuple[int, int] = (0, 0)


class Targeter:
    def __init__(self):
        self._jobs: queue.Queue = queue.Queue()
        self._uia = None
        self._is_word = None
        threading.Thread(target=self._run, name="herro-targeting", daemon=True).start()

    def resolve(self, x: int, y: int) -> Future:
        return self._submit(self._resolve, x, y)

    def prepare(self, text: str, trailing_space: bool, keep: set[str]) -> Future:
        """Fit text to what surrounds the caret in the focused field (see context.fit)."""
        return self._submit(self._prepare, text, trailing_space, keep)

    def writing_context(self, target_future=None, richer=False) -> Future:
        """Snapshot only the active editable field when dictation starts; no background scanning."""
        return self._submit(self._writing_context, target_future, richer)

    def selection_matches(self, snapshot) -> Future:
        return self._submit(self._selection_matches, snapshot)

    def select_recent(self, snapshot, text) -> Future:
        return self._submit(self._select_recent, snapshot, text)

    def _select_recent(self, snapshot, text):
        if snapshot.protected or user32.GetForegroundWindow() != snapshot.hwnd:
            return False
        focused, identity = self._focused()
        if not focused or not identity or identity != snapshot.focus_id:
            return False
        ctx = self._read_context(1600, 600, 12001, True)
        if not ctx or ctx.selected or ctx.before != snapshot.before or ctx.after != snapshot.after or not ctx.before.endswith(text):
            return False
        pattern = focused.GetCurrentPattern(self._U.UIA_TextPatternId).QueryInterface(self._U.IUIAutomationTextPattern)
        span = pattern.GetSelection().GetElement(0).Clone()
        span.MoveEndpointByUnit(self._U.TextPatternRangeEndpoint_Start, self._U.TextUnit_Character, -len(text))
        if span.GetText(-1) != text:
            return False
        span.Select()
        return True

    def ordinary_words(self, words: tuple[str, ...]) -> Future:
        """Which of these are ordinary words/phrases (so a dictionary alias would fire on normal speech)."""
        return self._submit(self._ordinary_words, words)

    def activate(self, target: Target) -> Future:
        """Focus the target. Result: "field" if Herro focused the text field itself, "window" if it only
        brought the window forward (the app restores its own caret), or "" if nothing changed."""
        return self._submit(self._activate, target)

    # --- worker thread --------------------------------------------------------------
    def _submit(self, fn, *args) -> Future:
        fut: Future = Future()
        self._jobs.put((fut, fn, args))
        return fut

    def _run(self) -> None:
        sys.coinit_flags = 0  # COINIT_MULTITHREADED, applied when comtypes initializes COM on this thread
        try:
            import comtypes
            import comtypes.client

            comtypes.CoInitializeEx(0)
            comtypes.client.GetModule("UIAutomationCore.dll")
            from comtypes.gen import UIAutomationClient as U

            uia = comtypes.CoCreateInstance(
                U.CUIAutomation8._reg_clsid_, interface=U.IUIAutomation2, clsctx=comtypes.CLSCTX_INPROC_SERVER
            )
            uia.ConnectionTimeout = FIND_TIMEOUT_MS
            uia.TransactionTimeout = FIND_TIMEOUT_MS
            self._U, self._uia = U, uia
            self._cond = uia.CreateAndConditionFromArray([
                uia.CreateOrConditionFromArray([
                    uia.CreatePropertyCondition(U.UIA_ControlTypePropertyId, U.UIA_EditControlTypeId),
                    uia.CreatePropertyCondition(U.UIA_ControlTypePropertyId, U.UIA_DocumentControlTypeId),
                    uia.CreatePropertyCondition(U.UIA_ControlTypePropertyId, U.UIA_ComboBoxControlTypeId),
                ]),
                uia.CreatePropertyCondition(U.UIA_IsOffscreenPropertyId, False),
                uia.CreatePropertyCondition(U.UIA_IsEnabledPropertyId, True),
            ])
            self._cache = uia.CreateCacheRequest()
            for pid in self._props():
                self._cache.AddProperty(pid)
            from .spell import make_checker

            self._is_word = make_checker()
        except Exception:  # noqa: BLE001 - targeting is optional; dictation still pastes into the focus
            log.exception("UI Automation unavailable")
        while True:
            fut, fn, args = self._jobs.get()
            if not fut.set_running_or_notify_cancel():
                continue
            try:
                fut.set_result(fn(*args) if self._uia is not None else None)
            except Exception as exc:  # noqa: BLE001
                log.exception("targeting failed")
                # Hand back a plain error: the original's traceback holds this thread's COM objects,
                # and releasing those on the UI thread crashes the process.
                fut.set_exception(RuntimeError(f"targeting failed: {exc}"))
                exc.__traceback__ = None
            finally:
                fut = fn = args = None

    def _props(self):
        U = self._U
        return (U.UIA_ControlTypePropertyId, U.UIA_BoundingRectanglePropertyId, U.UIA_IsKeyboardFocusablePropertyId,
                U.UIA_IsValuePatternAvailablePropertyId, U.UIA_ValueIsReadOnlyPropertyId,
                U.UIA_IsTextPatternAvailablePropertyId, U.UIA_FrameworkIdPropertyId)

    def _field(self, element, cached: bool) -> Field | None:
        get = element.GetCachedPropertyValue if cached else element.GetCurrentPropertyValue
        values = [get(pid) for pid in self._props()]
        control_type, rect, focusable, has_value, read_only, has_text, framework = values
        rect = tuple(int(v) for v in rect) if rect else None
        if is_editable(control_type, bool(focusable), bool(has_value), bool(read_only), bool(has_text),
                       framework or "", rect):
            return Field(rect)
        return None

    def _focused(self):
        try:
            element = self._uia.GetFocusedElement()
        except Exception:  # noqa: BLE001 - e.g. focus is in an elevated app
            return None, ()
        try:
            rid = tuple(element.GetRuntimeId())
        except Exception:  # noqa: BLE001
            rid = ()
        return element, rid

    def _find_fields(self, hwnd: int) -> list[Field]:
        root = self._uia.ElementFromHandle(hwnd)
        found = root.FindAllBuildCache(self._U.TreeScope_Descendants, self._cond, self._cache)
        return [f for i in range(found.Length) if (f := self._field(found.GetElement(i), cached=True))]

    def _resolve(self, x: int, y: int) -> Target | None:
        t0 = time.perf_counter()
        monitor = monitor_at(x, y)
        fg = user32.GetForegroundWindow() or 0
        focused, focus_id = self._focused()

        # 1. Already typing somewhere on this monitor.
        if fg and monitor_of(fg) == monitor and focused is not None and self._field(focused, cached=False):
            return Target(fg, process_name(fg), "focused field", keep_focus=True, focus_id=focus_id, point=(x, y))

        # 2. The window the pointer is over, or the top window on this monitor.
        hwnd = root_window_at(x, y)
        if not is_app_window(hwnd):
            hwnd = fg if (fg and is_app_window(fg) and monitor_of(fg) == monitor) else top_window_on_monitor(monitor)
        if not hwnd:
            return None
        app = process_name(hwnd)
        fields = self._find_fields(hwnd)
        if not fields:
            # Chromium/Electron apps (Claude, Antigravity, ChatGPT) often build their UIA tree lazily
            # on the first accessibility hit; wake the renderer and retry once while the user talks.
            try:
                self._uia.ElementFromPoint(self._U.tagPOINT(x, y))
            except Exception:  # noqa: BLE001
                pass
            time.sleep(0.08)
            fields = self._find_fields(hwnd)
        best = nearest(fields, x, y)
        log.info("target search in %s: %d fields, %.0f ms", app, len(fields), (time.perf_counter() - t0) * 1000)
        if best is None:
            if hwnd == fg:
                return None  # nothing to improve on; paste into whatever has focus
            return Target(hwnd, app, "window only", focus_id=focus_id, point=(x, y))
        return Target(
            hwnd, app, f"nearest of {len(fields)} fields", text_field=best, focus_id=focus_id, point=(x, y)
        )

    def _read_context(self, before_limit=CONTEXT_BEFORE, after_limit=CONTEXT_AFTER, selected_limit=1000,
                      single_selection=False) -> Surroundings | None:
        U = self._U
        focused, _ = self._focused()
        if focused is None or not self._field(focused, cached=False):
            return None
        if focused.GetCurrentPropertyValue(U.UIA_IsPasswordPropertyId):
            return None  # never read password fields
        pattern = focused.GetCurrentPattern(U.UIA_TextPatternId)
        if not pattern:
            return None
        text = pattern.QueryInterface(U.IUIAutomationTextPattern)
        selections = text.GetSelection()
        if not selections or selections.Length == 0:
            return None
        if single_selection and selections.Length != 1:
            return None
        sel = selections.GetElement(0)
        start, end = U.TextPatternRangeEndpoint_Start, U.TextPatternRangeEndpoint_End
        before = sel.Clone()
        before.MoveEndpointByRange(end, sel, start)
        before.MoveEndpointByUnit(start, U.TextUnit_Character, -before_limit)
        after = sel.Clone()
        after.MoveEndpointByRange(start, sel, end)
        after.MoveEndpointByUnit(end, U.TextUnit_Character, after_limit)
        return Surroundings(before.GetText(before_limit), after.GetText(after_limit), sel.GetText(selected_limit))

    def _writing_context(self, target_future=None, richer=False):
        from .writing import WritingContext
        from .app_context import classify

        hwnd = user32.GetForegroundWindow() or 0
        target = target_future.result(timeout=0) if target_future is not None else None
        if target is not None and target.hwnd != hwnd:
            return WritingContext(app=target.app)  # do not read an unrelated foreground app
        focused, focus_id = self._focused()
        if focused is None:
            return WritingContext(app=process_name(hwnd), hwnd=hwnd)
        if focused.GetCurrentPropertyValue(self._U.UIA_IsPasswordPropertyId):
            return WritingContext(protected=True, hwnd=hwnd, focus_id=focus_id)
        ctx = self._read_context(1600, 600, 12001, True)
        title = self._uia.ElementFromHandle(hwnd).CurrentName if hwnd else ""
        address, visible = self._active_labels(hwnd, focused) if richer else ('', '')
        site, category = classify(process_name(hwnd), title or '', address)
        return WritingContext(before=ctx.before if ctx else "", after=ctx.after if ctx else "",
                              selected=ctx.selected if ctx else "", app=process_name(hwnd),
                              title=title or "", hwnd=hwnd, focus_id=focus_id, site=site,
                              category=category, visible=visible)

    def _active_labels(self, hwnd, focused):
        """Bounded labels from this active window only; never screenshots or other windows."""
        from urllib.parse import urlsplit
        U, walker = self._U, self._uia.ControlViewWalker
        deadline = time.monotonic() + .2
        root = self._uia.ElementFromHandle(hwnd)
        address, pieces = '', []
        # Browser chrome is deep in the window tree. Query only its visible address control.
        if process_name(hwnd).casefold() in {'chrome', 'msedge', 'firefox', 'brave', 'vivaldi', 'opera'}:
            try:
                names = self._uia.CreateOrConditionFromArray([
                    self._uia.CreatePropertyCondition(U.UIA_NamePropertyId, name)
                    for name in ('Address and search bar', 'Address bar', 'Search or enter address')])
                condition = self._uia.CreateAndConditionFromArray([
                    names, self._uia.CreatePropertyCondition(U.UIA_ControlTypePropertyId, 50004),
                    self._uia.CreatePropertyCondition(U.UIA_IsOffscreenPropertyId, False)])
                node = root.FindFirst(U.TreeScope_Descendants, condition)
                if node:
                    pattern = node.GetCurrentPattern(U.UIA_ValuePatternId)
                    if pattern:
                        value = pattern.QueryInterface(U.IUIAutomationValuePattern).CurrentValue
                        parsed = urlsplit(value if '://' in value else 'https://' + value)
                        if parsed.hostname:
                            address = parsed.hostname + parsed.path
            except Exception:
                pass
        # Start at the focused document, not at toolbars or unrelated browser tabs.
        neighborhood, parent = focused, focused
        for _ in range(6):
            if time.monotonic() >= deadline:
                break
            try:
                parent = walker.GetParentElement(parent)
                if not parent or parent.CurrentControlType == 50032:
                    break
                neighborhood = parent
                if parent.CurrentControlType == 50030:
                    break
            except Exception:
                break
        pending, count = [(neighborhood, 0)], 0
        while pending and count < 70 and time.monotonic() < deadline and sum(map(len, pieces)) < 1800:
            node, depth = pending.pop()
            count += 1
            try:
                if node.CurrentIsOffscreen or node.GetCurrentPropertyValue(U.UIA_IsPasswordPropertyId):
                    continue
                name, kind = node.CurrentName or '', node.CurrentControlType
                if kind in (50020, 50005) and name.strip():  # text / hyperlink labels
                    pieces.append(name[:180])
                if depth < 6:
                    children, child = [], walker.GetFirstChildElement(node)
                    while child and len(children) < 16 and time.monotonic() < deadline:
                        children.append((child, depth + 1))
                        child = walker.GetNextSiblingElement(child)
                    pending.extend(reversed(children))
            except Exception:
                continue
        return address[:240], '\n'.join(dict.fromkeys(pieces))[:1800]

    def _selection_matches(self, snapshot) -> bool:
        if snapshot.protected or not snapshot.selected or user32.GetForegroundWindow() != snapshot.hwnd:
            return False
        focused, focus_id = self._focused()
        if focused is None or not snapshot.focus_id or focus_id != snapshot.focus_id:
            return False
        ctx = self._read_context(1600, 600, 12001, True)
        return ctx is not None and (ctx.before, ctx.after, ctx.selected) == (
            snapshot.before, snapshot.after, snapshot.selected)

    def _prepare(self, text: str, trailing_space: bool, keep: set[str]) -> str:
        try:
            ctx = self._read_context()
        except Exception:  # noqa: BLE001 - apps without a usable text pattern
            ctx = None
        log.debug("context: %s", "found" if ctx else "none")
        return fit(text, ctx, trailing_space, self._is_word, keep)

    def _ordinary_words(self, words: tuple[str, ...]) -> set[str]:
        if self._is_word is None:
            return set()
        return {w for w in words if w and all(self._is_word(part.lower()) for part in w.split())}

    def _allow_foreground(self) -> None:
        # Windows lets the process that sent the last input change the foreground window.
        user32.keybd_event(0xE8, 0, 0, None)
        user32.keybd_event(0xE8, 0, 2, None)

    def _has_focus(self, fld: Field) -> bool:
        focused, _ = self._focused()
        if focused is None:
            return False
        try:
            r = focused.CurrentBoundingRectangle
            if hasattr(r, "left"):
                rect = (int(r.left), int(r.top), int(r.right - r.left), int(r.bottom - r.top))
            else:
                rect = tuple(int(v) for v in r)
        except Exception:  # noqa: BLE001
            return False
        left, top, w, h = fld.rect
        return rect[2] > 0 and left <= rect[0] and top <= rect[1] and rect[0] + rect[2] <= left + w \
            and rect[1] + rect[3] <= top + h

    def _activate(self, target: Target) -> str:
        if target.keep_focus:
            return ""
        # If you clicked into a text field while talking, that wins.
        focused, focus_id = self._focused()
        log.debug("activate: focus now %s, at start %s", focus_id, target.focus_id)
        if focused is not None and focus_id != target.focus_id and self._field(focused, cached=False):
            log.info("focus changed during dictation; pasting there")
            return ""

        moved = ""
        if (user32.GetForegroundWindow() or 0) != target.hwnd:
            self._allow_foreground()
            user32.SetForegroundWindow(target.hwnd)
            deadline = time.monotonic() + 0.4
            while (user32.GetForegroundWindow() or 0) != target.hwnd and time.monotonic() < deadline:
                time.sleep(0.01)
            moved = "window"
        fld = target.text_field
        if fld is None and moved == "window":
            # Backgrounded apps sometimes only expose their UIA fields once brought forward.
            focused_now, _ = self._focused()
            if focused_now is not None and self._field(focused_now, cached=False):
                return moved
            try:
                fld = nearest(self._find_fields(target.hwnd), *target.point)
            except Exception:  # noqa: BLE001
                fld = None
        if fld is None:
            return moved
        if self._has_focus(fld):
            return moved
        try:
            elem = self._uia.ElementFromPoint(self._U.tagPOINT(*fld.center))
            if elem:
                elem.SetFocus()
        except Exception:  # noqa: BLE001
            pass
        time.sleep(0.05)
        if not self._has_focus(fld):
            # The window may have moved, scrolled or closed since the search; a click at stale
            # coordinates would land on whatever sits there now (Send, Delete, a link).
            if root_window_at(*fld.center) != target.hwnd:
                log.info("target moved since the search; not clicking")
                return moved
            self._click(*fld.center)
            time.sleep(0.05)
        # Only claim the field when focus is confirmed; the caller sends Ctrl+End on "field".
        return "field" if self._has_focus(fld) else moved

    @staticmethod
    def _click(x: int, y: int) -> None:
        back = cursor_pos()
        user32.SetCursorPos(x, y)
        time.sleep(0.01)
        user32.mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, None)
        time.sleep(0.01)
        user32.mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, None)
        time.sleep(0.01)
        user32.SetCursorPos(*back)
