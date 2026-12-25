"""UI-only observation for the real Herro Python-versus-Rust benchmark.

Injected with PYTHONPATH into isolated benchmark launches. Application source,
constructors, capture, recognition, cleanup, history and paste implementations
stay intact. Both use their existing HERRO_FAKE_AUDIO file-input path. Python is
required here because the observed presentation boundary is PySide6.
"""
import os
import sys


def _ui_mode(arguments):
    """Recognize entry points, never helpers or the speech worker."""
    arguments = [str(value) for value in arguments]
    index = 1  # sys.orig_argv starts with the Python executable.
    while index < len(arguments):
        value = arguments[index]
        if value == '-m':
            return 'rust' if index + 1 < len(arguments) and arguments[index + 1] == 'herro.ui_client' else None
        if value in ('-c', '-'):
            return None
        if value in ('-W', '-X', '--check-hash-based-pycs'):
            index += 2
        elif value.startswith('-'):
            index += 1
        else:
            return 'legacy' if os.path.basename(value).casefold() == 'herro.pyw' else None
    return None


_mode = _ui_mode(getattr(sys, 'orig_argv', sys.argv))
if _mode and os.environ.get('HERRO_BENCH_EVENTS') and os.environ.get('HERRO_BENCH_COMMANDS'):
    import ctypes
    from ctypes import wintypes
    import hashlib
    import json
    from pathlib import Path
    import time

    from PySide6.QtCore import QObject, QEvent, Qt, QTimer
    from PySide6.QtWidgets import QApplication, QLabel

    _events = Path(os.environ['HERRO_BENCH_EVENTS'])
    _commands = Path(os.environ['HERRO_BENCH_COMMANDS'])
    _sample = Path(os.environ.get('HERRO_BENCH_SAMPLE', ''))
    _expected_rows = int(os.environ.get('HERRO_BENCH_HISTORY_ROWS', '300'))
    _hide_home = os.environ.get('HERRO_BENCH_HIDE_HOME', '0') == '1'
    _home_mode = 'hidden' if _hide_home else 'visible'
    _fixture_state_path = Path(os.environ.get('HERRO_BENCH_EDITOR_STATE', ''))
    _fixture_events_path = Path(os.environ.get('HERRO_BENCH_EDITOR_EVENTS', ''))
    _fixture_commands_path = Path(os.environ.get('HERRO_BENCH_EDITOR_COMMANDS', ''))
    _fixture_nonce = os.environ.get('HERRO_BENCH_EDITOR_NONCE', '')
    _user32 = ctypes.WinDLL('user32', use_last_error=True)
    _user32.GetForegroundWindow.argtypes = []
    _user32.GetForegroundWindow.restype = wintypes.HWND
    _user32.GetAncestor.argtypes = [wintypes.HWND, wintypes.UINT]
    _user32.GetAncestor.restype = wintypes.HWND
    _user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
    _user32.GetWindowThreadProcessId.restype = wintypes.DWORD


    def _emit(event, *, qpc_ns=None, **metadata):
        row = {'event': event, 'qpc_ns': time.perf_counter_ns() if qpc_ns is None else qpc_ns,
               'pid': os.getpid(), 'mode': _mode, **metadata}
        encoded = json.dumps(row, ensure_ascii=False, allow_nan=False, separators=(',', ':')) + '\n'
        _events.parent.mkdir(parents=True, exist_ok=True)
        with _events.open('a', encoding='utf-8', newline='\n') as stream:
            stream.write(encoded)


    class _Observer(QObject):
        def __init__(self, qapp):
            super().__init__(qapp)
            self.qapp = qapp
            self.owner = None
            self.window = None
            self.current = None
            self.backend = ''
            self.marked = set()
            self.commands_seen = set()
            self.closing = False
            self._connected = False
            self._guard_installed = False
            self._fixture_events_offset = 0
            self.timer = QTimer(self, interval=100, timeout=self.tick)
            qapp.installEventFilter(self)
            self.timer.start()
            self.discover()
            _emit('probe_attached', qt_platform=qapp.platformName())

        def mark(self, event, **metadata):
            if event in self.marked:
                return
            self.marked.add(event)
            _emit(event, **metadata)
            self.maybe_ready()

        def eventFilter(self, watched, event):
            if event.type() == QEvent.Type.Paint:
                window = watched.window() if hasattr(watched, 'window') else None
                if window is not None and type(window).__name__ == 'MainWindow':
                    self.mark('first_paint')
                    self.discover()
                    self.observe()
            return False

        def discover(self):
            if self.owner is None:
                if _mode == 'rust':
                    self.owner = getattr(self.qapp, 'herro_view', None)
                else:
                    self.owner = next((getattr(window, 'app', None) for window in self.qapp.topLevelWidgets()
                                       if type(window).__name__ == 'MainWindow'), None)
            if self.owner is None:
                return
            self.window = getattr(self.owner, 'window', None)
            if not self._connected:
                if _mode == 'rust':
                    self.owner.bridge.event.connect(self.core_event)
                else:
                    self.owner.sig_engine.connect(self.engine_event)
                self._connected = True
            if ('ui_ready' not in self.marked and self.window is not None
                    and (_mode == 'legacy' or getattr(self.owner, '_ready', False))):
                module = sys.modules.get(type(self.owner).__module__)
                source = getattr(module, '__file__', '')
                digest = hashlib.sha256(Path(source).read_bytes()).hexdigest() if source and Path(source).is_file() else None
                self.mark('ui_ready', source_file=source, source_sha256=digest, launcher=sys.argv[0])

        def observe(self):
            if self.owner is None or self.window is None:
                return
            status = str(getattr(self.owner, 'engine_status', ''))
            if status.startswith('Ready'):
                self.backend = status
                self.mark('model_ready', backend=status)
            elif status.startswith('Model failed'):
                self.error('model_load_failed', 'startup')
            if 'history_ready' not in self.marked and 'first_paint' in self.marked:
                home = getattr(self.window, 'home', None)
                count = len(home.findChildren(QLabel, 'Body')) if home is not None else 0
                if count >= _expected_rows:
                    self.mark('history_ready', body_labels=count, expected_rows=_expected_rows)

        def maybe_ready(self):
            required = {'ui_ready', 'first_paint', 'history_ready', 'model_ready'}
            if required <= self.marked and 'ready' not in self.marked:
                self.marked.add('ready')
                _emit('ready', backend=self.backend, history_rows=_expected_rows,
                      home_mode=_home_mode, startup_main_home_visible=bool(self.window.isVisible()))
                if _hide_home:
                    self.window.hide()
                    _emit('home_hidden', main_home_visible=bool(self.window.isVisible()), home_mode=_home_mode)
                _emit('home_visibility_changed', main_home_visible=bool(self.window.isVisible()), home_mode=_home_mode)

        def engine_event(self, status):
            if str(status).startswith('Ready'):
                self.backend = str(status)
                self.mark('model_ready', backend=self.backend)

        def core_event(self, event, data):
            if event in ('engine', 'engine_status'):
                status = data.get('status', data.get('message', '')) if isinstance(data, dict) else str(data)
                self.engine_event(status)
            if event == 'input_sent' and self.current:
                self.current['input_sent'] = True
            elif event == 'error' and self.current:
                self.error('application_error', 'dictation')
            elif event == 'review' and self.current:
                self.error('dictation_went_to_review', 'dictation')

        def tick(self):
            if self.closing:
                return
            try:
                self.discover()
                self.observe()
                self.read_command()
                self.read_fixture_events()
                self.try_pasted()
                if self.current and time.perf_counter_ns() - self.current['begin_ns'] > 60_000_000_000:
                    self.error('dictation_timeout', 'dictation')
            except Exception as exc:
                # Exception type is diagnostic metadata. Never serialize its
                # payload, which could contain profile text or a transcript.
                self.error('probe_' + type(exc).__name__, 'observer')

        def read_command(self):
            if not _commands.is_file():
                return
            data = _commands.read_bytes()
            if len(data) > 65536:
                self.error('oversized_command', 'command')
                return
            try:
                command = json.loads(data)
            except (ValueError, UnicodeError):
                return  # Atomic replacement may briefly leave no readable file.
            command_id = command.get('id') if isinstance(command, dict) else None
            if command_id is None or str(command_id) in self.commands_seen:
                return
            self.commands_seen.add(str(command_id))
            operation = command.get('op')
            if operation == 'quit':
                _emit('quitting', command_id=command_id)
                self.closing = True
                self.timer.stop()
                if self.owner is not None:
                    self.owner.quit()
                else:
                    self.qapp.quit()
            elif operation == 'dictate':
                self.begin_clip(command_id, str(command.get('clip_id', command_id)))
            else:
                self.error('unknown_command', 'command')

        def configuration_valid(self):
            settings = self.owner.settings
            return (bool(settings.auto_paste) and not settings.smart_target and not settings.match_context
                    and not settings.ai_context and not settings.sounds and not settings.mute_audio
                    and bool(settings.restore_clipboard)
                    and self.qapp.platformName() == 'windows'
                    and all(os.environ.get('HERRO_BENCH_EDITOR_' + name)
                            for name in ('STATE', 'EVENTS', 'COMMANDS', 'NONCE'))
                    and os.path.normcase(os.path.abspath(os.environ.get('HERRO_FAKE_AUDIO', '')))
                    == os.path.normcase(os.path.abspath(str(_sample))))

        def fixture_state(self):
            try:
                raw = _fixture_state_path.read_bytes()
                if len(raw) > 65536:
                    return None
                state = json.loads(raw)
                if not isinstance(state, dict) or state.get('protocol') != 1 or state.get('nonce') != _fixture_nonce:
                    return None
                if state.get('qtplatform') != 'windows':
                    return None
                hwnd, expected_pid, expected_thread = state.get('hwnd'), state.get('pid'), state.get('main_thread')
                if not all(isinstance(value, int) and value > 0 for value in (hwnd, expected_pid, expected_thread)):
                    return None
                pid = wintypes.DWORD()
                thread = _user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
                if pid.value != expected_pid or thread != expected_thread:
                    return None
                return state
            except (ValueError, OSError, TypeError):
                return None

        def prepare_editor(self):
            command = {'id': self.current['token'], 'op': 'prepare', 'token': self.current['token'],
                       'nonce': _fixture_nonce}
            temporary = _fixture_commands_path.with_name(_fixture_commands_path.name + f'.tmp.{os.getpid()}')
            temporary.write_text(json.dumps(command, separators=(',', ':')), encoding='utf-8')
            os.replace(temporary, _fixture_commands_path)

        def focus_metadata(self):
            foreground = _user32.GetForegroundWindow()
            root = _user32.GetAncestor(foreground, 2) if foreground else None
            pid = wintypes.DWORD()
            if foreground:
                _user32.GetWindowThreadProcessId(foreground, ctypes.byref(pid))
            active = self.qapp.activeWindow()
            state = self.fixture_state() or {}
            return {'foreground_hwnd': int(foreground or 0), 'foreground_root_hwnd': int(root or 0),
                    'foreground_pid': pid.value, 'editor_hwnd': state.get('hwnd', 0),
                    'editor_pid': state.get('pid', 0),
                    'editor_has_focus': bool(state.get('focus_ready', False)),
                    'editor_visible': bool(state.get('visible', False)),
                    'qt_active_window_hwnd': int(active.winId()) if active else 0,
                    'qt_platform': self.qapp.platformName()}

        def owned_focus(self):
            state = self.fixture_state()
            if (not state or not self.current or not state.get('visible') or not state.get('focus_ready')
                    or state.get('prepared_token') != self.current['token']):
                return False
            foreground = _user32.GetForegroundWindow()
            root = _user32.GetAncestor(foreground, 2) if foreground else None
            pid = wintypes.DWORD()
            if foreground:
                _user32.GetWindowThreadProcessId(foreground, ctypes.byref(pid))
            return int(root or 0) == state['hwnd'] and pid.value == state['pid']

        def install_legacy_guards(self):
            if self._guard_installed or _mode != 'legacy':
                return
            import herro.inject as inject
            original_paste = self.owner._paste
            original_ctrl_v = inject._send_ctrl_v

            def guarded_paste(text, *args, **kwargs):
                if not self.current or self.current['failed'] or not self.owned_focus() or self.closing:
                    self.error('focus_changed_before_paste', 'paste_guard', **self.focus_metadata())
                    return
                self.current['expected_text'] = text
                return original_paste(text, *args, **kwargs)

            def guarded_ctrl_v():
                if not self.current or self.current['failed'] or not self.owned_focus() or self.closing:
                    self.error('focus_changed_before_input', 'paste_guard', **self.focus_metadata())
                    return
                return original_ctrl_v()

            self.owner._paste = guarded_paste
            inject._send_ctrl_v = guarded_ctrl_v
            self._guard_installed = True

        def history_ids(self):
            if _mode != 'rust':
                return set()
            rows = self.owner.store._cache.get(('history', ''), [])
            return {row.get('id') for row in rows if isinstance(row, dict)}

        def begin_clip(self, command_id, clip_id):
            if 'ready' not in self.marked:
                self.error('not_ready', 'command')
                return
            if self.current is not None:
                self.error('overlapping_clip', 'command')
                return
            if not self.configuration_valid() or not _sample.is_file():
                self.error('configuration_mismatch', 'command')
                return
            if bool(self.window.isVisible()) == _hide_home:
                self.error('home_visibility_mismatch', 'command', home_mode=_home_mode,
                           main_home_visible=bool(self.window.isVisible()))
                return
            self.current = {'clip_id': clip_id, 'command_id': command_id,
                            'begin_ns': time.perf_counter_ns(), 'stop_ns': None,
                            'snapshots': [], 'input_sent': False, 'expected_text': None,
                            'old_history_ids': self.history_ids(), 'pasted': False, 'failed': False,
                            'token': f'{os.getpid()}:{command_id}:{clip_id}'}
            _emit('command_received', command_id=command_id, clip_id=clip_id, op='dictate',
                  home_mode=_home_mode, main_home_visible=bool(self.window.isVisible()))
            self.install_legacy_guards()
            self.prepare_editor()
            QTimer.singleShot(50, self.start_capture)

        def start_capture(self):
            if not self.current or self.current['failed']:
                return
            if not self.owned_focus():
                state = self.fixture_state()
                if state and state.get('error'):
                    self.error('external_editor_' + str(state['error']), 'focus_guard', **self.focus_metadata())
                    return
                if time.perf_counter_ns() - self.current['begin_ns'] <= 3_000_000_000:
                    QTimer.singleShot(50, self.start_capture)
                    return
                self.error('focus_changed_before_start', 'focus_guard', **self.focus_metadata())
                return
            if bool(self.window.isVisible()) == _hide_home:
                self.error('home_visibility_mismatch', 'focus_guard', home_mode=_home_mode,
                           main_home_visible=bool(self.window.isVisible()))
                return
            _emit('focus_acquired', clip_id=self.current['clip_id'], home_mode=_home_mode,
                  main_home_visible=bool(self.window.isVisible()), **self.focus_metadata())
            if _mode == 'legacy':
                self.owner.on_start()
                if not self.owner._recording:
                    self.error('capture_start_rejected', 'capture')
                    return
                self.capture_started()
            else:
                self.owner.request('dictation.start', {}, lambda _: self.capture_started(),
                                   lambda _: self.error('capture_start_rejected', 'capture'))

        def capture_started(self):
            if not self.current or self.current['failed']:
                return
            _emit('capture_started', clip_id=self.current['clip_id'], command_id=self.current['command_id'])
            QTimer.singleShot(400, self.stop_capture)

        def stop_capture(self):
            if not self.current or self.current['failed']:
                return
            if not self.owned_focus():
                self.error('focus_changed_before_stop', 'focus_guard', **self.focus_metadata())
                return
            # No logging or observer work occurs between the timestamp and the
            # actual frontend stop call/queue operation under measurement.
            self.current['stop_ns'] = time.perf_counter_ns()
            if _mode == 'legacy':
                self.owner.on_stop()
            else:
                self.owner.request('dictation.stop', {}, on_error=lambda _: self.error('capture_stop_rejected', 'capture'))
            _emit('capture_stop', clip_id=self.current['clip_id'], command_id=self.current['command_id'],
                  stop_ns=self.current['stop_ns'])

        def read_fixture_events(self):
            if not _fixture_events_path.is_file():
                return
            with _fixture_events_path.open('rb') as stream:
                stream.seek(self._fixture_events_offset)
                while True:
                    position = stream.tell()
                    line = stream.readline(65537)
                    if not line or not line.endswith(b'\n'):
                        self._fixture_events_offset = position
                        break
                    self._fixture_events_offset = stream.tell()
                    if len(line) > 65536:
                        self.error('external_editor_oversized_event', 'fixture')
                        break
                    try:
                        row = json.loads(line)
                    except ValueError:
                        continue
                    current = self.current
                    state = self.fixture_state()
                    if (not current or current['failed'] or current['stop_ns'] is None or not state
                            or row.get('event') != 'text' or row.get('nonce') != _fixture_nonce
                            or row.get('pid') != state['pid'] or row.get('token') != current['token']
                            or not isinstance(row.get('qpc_ns'), int) or row['qpc_ns'] < current['stop_ns']
                            or not row.get('characters')):
                        continue
                    current['snapshots'].append(row)
                    current['snapshots'] = current['snapshots'][-32:]

        def try_pasted(self):
            current = self.current
            if not current or current['failed'] or current['pasted'] or not current['snapshots']:
                return
            if not self.owned_focus():
                self.error('focus_changed_during_paste', 'focus_guard', **self.focus_metadata())
                return
            if time.perf_counter_ns() - current['snapshots'][-1]['qpc_ns'] < 100_000_000:
                return
            if _mode == 'legacy':
                expected = current['expected_text']
                expected_hash = hashlib.sha256(expected.encode('utf-8')).hexdigest() if expected is not None else None
                matches = lambda row: expected_hash is not None and row.get('text_sha256') == expected_hash
            else:
                if not current['input_sent']:
                    return
                rows = self.owner.store._cache.get(('history', ''), [])
                expected = next((row.get('text') for row in rows if isinstance(row, dict)
                                 and row.get('id') not in current['old_history_ids']), None)
                expected_hash = hashlib.sha256(expected.strip().encode('utf-8')).hexdigest() if expected is not None else None
                matches = lambda row: expected_hash is not None and row.get('stripped_sha256') == expected_hash
            actual = current['snapshots'][-1]
            if not matches(actual):
                return
            # The endpoint is the first textChanged event containing the full
            # final value, not a preceding partial event or this confirmation.
            endpoint = next((row['qpc_ns'] for row in current['snapshots']
                             if row.get('text_sha256') == actual.get('text_sha256') and matches(row)), None)
            if endpoint is None:
                return
            current['pasted'] = True
            _emit('pasted', qpc_ns=endpoint, clip_id=current['clip_id'], command_id=current['command_id'],
                  stop_ns=current['stop_ns'], latency_ms=(endpoint - current['stop_ns']) / 1_000_000.0,
                  text_sha256=actual['text_sha256'], stripped_sha256=actual['stripped_sha256'],
                  characters=actual['characters'], editor_pid=actual['pid'], editor_token=current['token'],
                  home_mode=_home_mode, main_home_visible=bool(self.window.isVisible()))
            QTimer.singleShot(1000, self.clip_done)

        def clip_done(self):
            if not self.current:
                return
            _emit('clip_done', clip_id=self.current['clip_id'], command_id=self.current['command_id'],
                  ok=bool(self.current['pasted'] and not self.current['failed']),
                  home_mode=_home_mode, main_home_visible=bool(self.window.isVisible()))
            self.current = None

        def error(self, code, stage, **details):
            if self.closing:
                return
            metadata = {'code': code, 'stage': stage, **details}
            if self.current:
                if self.current['failed']:
                    return
                self.current['failed'] = True
                metadata.update(clip_id=self.current['clip_id'], command_id=self.current['command_id'])
                try:
                    if _mode == 'legacy' and self.owner._recording:
                        self.owner.on_cancel(True)
                    elif _mode == 'rust':
                        self.owner.bridge.notify('dictation.cancel', {})
                except Exception:
                    pass
            _emit('error', **metadata)


    if not getattr(QApplication, '_herro_benchmark_patched', False):
        _original_exec = QApplication.exec

        def _instrumented_exec(qapp=None):
            qapp = qapp or QApplication.instance()
            observer = _Observer(qapp)
            qapp._herro_benchmark_observer = observer
            _emit('exec_enter')
            return _original_exec()

        QApplication.exec = _instrumented_exec
        QApplication._herro_benchmark_patched = True
