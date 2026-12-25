"""Controlled external Qt target for real Herro paste benchmarks.

This is a separate, unmeasured process. Its files contain window identities,
timestamps and text hashes only. It never imports Herro or a speech runtime.
"""
import ctypes
from ctypes import wintypes
import hashlib
import json
import os
from pathlib import Path
import sys
import time

from PySide6.QtCore import QObject, QTimer, Qt
from PySide6.QtWidgets import QApplication, QPlainTextEdit


class POINT(ctypes.Structure):
    _fields_ = [('x', wintypes.LONG), ('y', wintypes.LONG)]


class MOUSEINPUT(ctypes.Structure):
    _fields_ = [('dx', wintypes.LONG), ('dy', wintypes.LONG), ('mouseData', wintypes.DWORD),
                ('dwFlags', wintypes.DWORD), ('time', wintypes.DWORD), ('dwExtraInfo', ctypes.c_size_t)]


class INPUTUNION(ctypes.Union):
    _fields_ = [('mi', MOUSEINPUT)]


class INPUT(ctypes.Structure):
    _fields_ = [('type', wintypes.DWORD), ('data', INPUTUNION)]


user32 = ctypes.WinDLL('user32', use_last_error=True)
kernel32 = ctypes.WinDLL('kernel32', use_last_error=True)
for name, arguments, result in [
    ('GetForegroundWindow', [], wintypes.HWND),
    ('GetAncestor', [wintypes.HWND, wintypes.UINT], wintypes.HWND),
    ('GetWindowThreadProcessId', [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)], wintypes.DWORD),
    ('GetClientRect', [wintypes.HWND, ctypes.POINTER(wintypes.RECT)], wintypes.BOOL),
    ('ClientToScreen', [wintypes.HWND, ctypes.POINTER(POINT)], wintypes.BOOL),
    ('WindowFromPhysicalPoint', [POINT], wintypes.HWND),
    ('GetPhysicalCursorPos', [ctypes.POINTER(POINT)], wintypes.BOOL),
    ('SetPhysicalCursorPos', [ctypes.c_int, ctypes.c_int], wintypes.BOOL),
    ('SetForegroundWindow', [wintypes.HWND], wintypes.BOOL),
    ('SetFocus', [wintypes.HWND], wintypes.HWND),
    ('SetWindowPos', [wintypes.HWND, wintypes.HWND, ctypes.c_int, ctypes.c_int,
                      ctypes.c_int, ctypes.c_int, wintypes.UINT], wintypes.BOOL),
    ('SendInput', [wintypes.UINT, ctypes.POINTER(INPUT), ctypes.c_int], wintypes.UINT),
]:
    function = getattr(user32, name)
    function.argtypes, function.restype = arguments, result
kernel32.GetCurrentThreadId.argtypes = []
kernel32.GetCurrentThreadId.restype = wintypes.DWORD


def atomic_json(path, value):
    temporary = path.with_name(path.name + f'.tmp.{os.getpid()}')
    temporary.write_text(json.dumps(value, ensure_ascii=False, separators=(',', ':')), encoding='utf-8')
    os.replace(temporary, path)


class Editor(QObject):
    def __init__(self, qapp, state, events, commands, nonce):
        super().__init__(qapp)
        self.qapp, self.state, self.events, self.commands, self.nonce = qapp, state, events, commands, nonce
        self.widget = QPlainTextEdit()
        self.widget.setWindowTitle('Herro benchmark external input')
        self.widget.setAccessibleName('Herro benchmark external owned editor')
        self.widget.setWindowFlag(Qt.WindowType.WindowStaysOnTopHint, True)
        self.widget.resize(900, 320)
        self.widget.textChanged.connect(self.text_changed)
        self.token = None
        self.prepared = None
        self.focus_ready = False
        self.pending = None
        self.seen = set()
        self.error_code = None
        self.hwnd = int(self.widget.winId())
        self.thread = int(kernel32.GetCurrentThreadId())
        self.publish()
        self.timer = QTimer(self, interval=50, timeout=self.poll)
        self.timer.start()

    def emit(self, event, **metadata):
        row = {'event': event, 'qpc_ns': time.perf_counter_ns(), 'pid': os.getpid(),
               'nonce': self.nonce, 'token': self.token, **metadata}
        with self.events.open('a', encoding='utf-8', newline='\n') as stream:
            stream.write(json.dumps(row, ensure_ascii=False, separators=(',', ':')) + '\n')

    def publish(self):
        atomic_json(self.state, {'protocol': 1, 'pid': os.getpid(), 'hwnd': self.hwnd,
                                'nonce': self.nonce, 'prepared_token': self.prepared,
                                'visible': self.widget.isVisible(), 'main_thread': self.thread,
                                'qtplatform': self.qapp.platformName(), 'focus_ready': self.focus_ready,
                                'error': self.error_code})

    def own_window(self, hwnd):
        if not hwnd:
            return False
        pid = wintypes.DWORD()
        thread = user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        root = user32.GetAncestor(hwnd, 2)
        return (int(root or 0) == self.hwnd and pid.value == os.getpid()
                and thread == self.thread == kernel32.GetCurrentThreadId())

    def focused(self):
        return self.own_window(user32.GetForegroundWindow()) and self.widget.hasFocus()

    def activate(self):
        self.widget.show()
        self.widget.showNormal()
        self.widget.raise_()
        self.widget.activateWindow()
        self.widget.setFocus(Qt.FocusReason.OtherFocusReason)
        if self.own_window(self.hwnd):
            user32.SetWindowPos(self.hwnd, wintypes.HWND(-1), 0, 0, 0, 0, 0x13)
            user32.SetForegroundWindow(self.hwnd)
            if self.own_window(user32.GetForegroundWindow()):
                user32.SetFocus(self.hwnd)

    def guarded_click(self):
        """A real click grants foreground only inside the attested owned editor."""
        if not self.own_window(self.hwnd):
            return False
        rect = wintypes.RECT()
        if not user32.GetClientRect(self.hwnd, ctypes.byref(rect)):
            return False
        point = POINT((rect.left + rect.right) // 2, (rect.top + rect.bottom) // 2)
        if not user32.ClientToScreen(self.hwnd, ctypes.byref(point)):
            return False
        if not self.own_window(user32.WindowFromPhysicalPoint(point)):
            return False
        previous = POINT()
        if not user32.GetPhysicalCursorPos(ctypes.byref(previous)):
            return False
        try:
            if not user32.SetPhysicalCursorPos(point.x, point.y):
                return False
            actual = POINT()
            if not user32.GetPhysicalCursorPos(ctypes.byref(actual)):
                return False
            # Immediate readback is mandatory. A changed/covered window gets no
            # click and consequently no later application paste permission.
            if not self.own_window(user32.WindowFromPhysicalPoint(actual)):
                return False
            down = INPUT(0, INPUTUNION(mi=MOUSEINPUT(0, 0, 0, 0x0002, 0, 0)))
            up = INPUT(0, INPUTUNION(mi=MOUSEINPUT(0, 0, 0, 0x0004, 0, 0)))
            inputs = (INPUT * 2)(down, up)
            sent = user32.SendInput(2, inputs, ctypes.sizeof(INPUT))
            if sent == 1:
                # Release only the injected button we know was sent, preventing
                # a partial input operation from leaving it held.
                user32.SendInput(1, ctypes.byref(up), ctypes.sizeof(INPUT))
            if sent != 2:
                return False
            self.emit('focus_click', target_hwnd=self.hwnd, target_pid=os.getpid(),
                      target_thread=self.thread, input_count=sent)
            return True
        finally:
            restored = bool(user32.SetPhysicalCursorPos(previous.x, previous.y))
            self.emit('cursor_restored', success=restored)
            if not restored:
                self.error_code = 'cursor_restore_failed'

    def prepare(self, token):
        self.prepared = None
        self.focus_ready = False
        self.error_code = None
        self.widget.clear()
        self.token = token
        self.pending = {'token': token, 'started': time.perf_counter_ns(), 'clicked': False}
        self.activate()
        self.publish()

    def poll(self):
        try:
            if self.commands.is_file():
                raw = self.commands.read_bytes()
                if len(raw) <= 65536:
                    command = json.loads(raw)
                    identifier = str(command.get('id', ''))
                    if (command.get('nonce') == self.nonce and identifier and identifier not in self.seen):
                        self.seen.add(identifier)
                        if command.get('op') == 'quit':
                            self.timer.stop()
                            self.widget.hide()
                            self.focus_ready = False
                            self.publish()
                            self.emit('quit')
                            self.qapp.quit()
                            return
                        if command.get('op') == 'prepare' and command.get('token'):
                            self.prepare(str(command['token']))
            if self.pending:
                elapsed = time.perf_counter_ns() - self.pending['started']
                if elapsed >= 100_000_000 and not self.focused() and not self.pending['clicked']:
                    self.pending['clicked'] = True
                    self.guarded_click()
                if self.error_code:
                    self.pending = None
                    self.publish()
                    self.emit('error', code=self.error_code)
                elif self.focused():
                    self.prepared = self.pending['token']
                    self.pending = None
                    self.focus_ready = True
                    self.publish()
                    self.emit('prepared', hwnd=self.hwnd, main_thread=self.thread)
                elif elapsed > 2_000_000_000:
                    self.pending = None
                    self.error_code = 'owned_focus_unavailable'
                    self.publish()
                    self.emit('error', code=self.error_code)
        except (ValueError, OSError):
            pass

    def text_changed(self):
        if self.token is None:
            return
        stamp = time.perf_counter_ns()
        text = self.widget.toPlainText()
        self.emit('text', qpc_ns=stamp, characters=len(text),
                  text_sha256=hashlib.sha256(text.encode('utf-8')).hexdigest(),
                  stripped_sha256=hashlib.sha256(text.strip().encode('utf-8')).hexdigest())


def main():
    names = ('STATE', 'EVENTS', 'COMMANDS', 'NONCE')
    values = [os.environ.get('HERRO_BENCH_EDITOR_' + name) for name in names]
    if not all(values):
        raise RuntimeError('External benchmark editor requires its four environment values')
    state, events, commands = [Path(value) for value in values[:3]]
    for path in (state, events, commands):
        path.parent.mkdir(parents=True, exist_ok=True)
    qapp = QApplication(['Herro benchmark external editor'])
    qapp.setQuitOnLastWindowClosed(False)
    if qapp.platformName() != 'windows':
        raise RuntimeError('External benchmark editor requires the Windows Qt platform')
    owner = Editor(qapp, state, events, commands, values[3])
    qapp.benchmark_editor = owner
    return qapp.exec()


if __name__ == '__main__':
    raise SystemExit(main())
