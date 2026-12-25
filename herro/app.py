"""Application controller: wires hotkey → microphone → local recognition and editing → paste."""
from __future__ import annotations

import ctypes
import logging
import os
import queue
import sys
import threading
import time
from dataclasses import replace

from PySide6.QtCore import QObject, Qt, QTimer, Signal
from PySide6.QtGui import QAction
from PySide6.QtNetwork import QLocalServer, QLocalSocket
from PySide6.QtWidgets import QApplication, QMenu, QStyleFactory, QSystemTrayIcon

from . import audio, inject
from .context import fit
from .config import DB_PATH, Settings, set_launch_at_login, setup_crash_reporting, setup_logging
from .engine import Engine
from .hotkey_host import HotkeyClient
from .hotkey import Hotkey
from .hud import Hud
from .mute import AudioMuter
from .store import Store
from .target import Targeter, cursor_pos
from .theme import app_icon, apply_appearance
from .ui import MainWindow
from .writing import WritingContext, WritingEngine
from .app_context import vocabulary_scope
from .learning import correction_pair
from .learning_ui import CorrectionToast

log = logging.getLogger("herro")
INSTANCE_KEY = "herro-single-instance"
MIN_SECONDS = 0.3
SILENCE_RMS = 0.004
MIN_SPEECH_SECONDS = 0.25  # less actual speech than this is a slip of the key
STALE_SECONDS = 30  # a clip still queued this long after recording is no longer wanted
MIC_WARM_SECONDS = 60  # keep the mic open this long after a dictation, ready for the next one
FEEDBACK_DELAY_MS = 120


class HerroApp(QObject):
    # Emitted from the hotkey/worker threads; Qt queues them onto the UI thread.
    sig_start = Signal()
    sig_stop = Signal()
    sig_cancel = Signal(bool)
    sig_lock = Signal()
    sig_result = Signal(object)
    sig_engine = Signal(str)
    sig_writer = Signal(str)
    sig_quick = Signal(str)
    sig_quick_result = Signal(object)

    def __init__(self, qapp: QApplication):
        super().__init__()
        self.qapp = qapp
        self.settings = Settings.load()
        self.store = Store(DB_PATH)
        self.engine = Engine()
        self.writing = WritingEngine()
        self.writer_status = "Standard local cleanup; no writing model"
        self.engine_status = "Loading speech model…"
        self.recorder = audio.Recorder()
        self.recorder.warm_seconds = MIC_WARM_SECONDS if self.settings.keep_mic_warm else 0
        self.hud = Hud(lambda: self.recorder.level)
        self.targeter = Targeter()
        self.muter = AudioMuter()
        self._target_app = ""
        self._target = None
        self._context = None
        self._recording_mode = "dictation"
        self._jobs: queue.Queue = queue.Queue()
        self._recording = False
        self._feedback = False
        self._session = 0
        self.quitting = False
        self._quick_clients = {}
        self._quick_busy = False
        self._last_paste = None
        self._watch = None
        self._watch_future = None
        self._correction_toast = None
        self._pending_original = ''

        # The keyboard hook lives in a helper process so this process can never stall it.
        self.hotkey = HotkeyClient(
            self.settings.hotkey, self.sig_start.emit, self.sig_stop.emit, self.sig_cancel.emit, self.sig_lock.emit,
            on_status=self.sig_engine.emit,
        )
        self.command_hotkey = None
        self.window = MainWindow(self)
        self._setup_tray()

        for sig, slot in [
            (self.sig_start, self.on_start), (self.sig_stop, self.on_stop), (self.sig_cancel, self.on_cancel),
            (self.sig_lock, self.on_lock), (self.sig_result, self.on_result), (self.sig_engine, self.on_engine),
            (self.sig_writer, self.on_writer),
            (self.sig_quick, self.on_quick), (self.sig_quick_result, self.on_quick_result),
        ]:
            sig.connect(slot)

        self.hotkey.start()
        if self.command_hotkey:
            self.command_hotkey.start()
        self._start_quick_clients()
        self._watch_timer = QTimer(self)
        self._watch_timer.timeout.connect(self.watch_correction)
        self._watch_timer.start(700)
        threading.Thread(target=self._worker, name="herro-transcriber", daemon=True).start()
        self.load_engine()

    # --- setup ---------------------------------------------------------------
    def _setup_tray(self) -> None:
        self.tray = QSystemTrayIcon(app_icon(), self)
        menu = QMenu()
        open_action = QAction("Open Herro", menu, triggered=self.show_window)
        self.pause_action = QAction("Pause dictation", menu, checkable=True, toggled=self.set_paused)
        quit_action = QAction("Quit Herro", menu, triggered=self.quit)
        menu.addAction(open_action)
        menu.addAction(self.pause_action)
        menu.addAction(QAction("Writing tools", menu, triggered=lambda: self.review_text("")))
        menu.addSeparator()
        menu.addAction(quit_action)
        self.tray.setContextMenu(menu)
        self.tray.activated.connect(
            lambda reason: self.show_window() if reason == QSystemTrayIcon.ActivationReason.Trigger else None
        )
        self._update_tray_tip()
        self.tray.show()
        self._menu = menu

    def _update_tray_tip(self) -> None:
        self.tray.setToolTip(f"Herro: hold {self.hotkey.hotkey.label} to dictate\n{self.engine_status}")

    def load_engine(self) -> None:
        self.engine_status = "Loading speech model…"
        self.window.set_status(self.engine_status)
        device = self.settings.device
        speech_model = self.settings.speech_model
        speech_language = self.settings.speech_language

        def run():
            try:
                status = f"Ready · {self.engine.load(device, speech_model, speech_language)}"
            except Exception as exc:  # noqa: BLE001
                status = f"Model failed to load: {exc}"
            if not self.quitting:
                self.sig_engine.emit(status)

        threading.Thread(target=run, name="herro-loader", daemon=True).start()

    def on_engine(self, status: str) -> None:
        self.engine_status = status
        self.window.set_status(status)
        self._update_tray_tip()


    def _start_quick_clients(self):
        for action, spec in self.settings.quick_shortcuts.items():
            if not spec or action != 'restore':
                continue
            client = HotkeyClient(spec, lambda action=action: self.sig_quick.emit(action),
                                  lambda: None, lambda quiet: None, lambda: None,
                                  on_status=self.sig_writer.emit)
            client.enabled = self.hotkey.enabled
            self._quick_clients[action] = client
            client.start()

    def on_quick(self, action):
        if action != 'restore':
            return
        client = self._quick_clients.get(action)
        if client:
            client.reset()
        if self._recording or self._quick_busy or self.quitting:
            return
        self._quick_busy = True
        future = self.targeter.writing_context(richer=self.settings.ai_context and self.settings.richer_context)
        def run():
            try:
                context = future.result(timeout=2) or WritingContext()
                result = {'restore': self._last_paste, 'context': context, 'action': action}
            except Exception as exc:
                result = {'error': str(exc)}
            if not self.quitting:
                self.sig_quick_result.emit(result)
        threading.Thread(target=run, daemon=True, name='herro-restore').start()

    def on_quick_result(self, result):
        self._quick_busy = False
        if self.quitting:
            return
        if 'error' in result:
            self._fail(result['error'][:110])
        elif 'restore' in result:
            last = result['restore']
            if not last:
                self._fail('No recent dictation to restore')
                return
            client = self._quick_clients.get('restore')
            if client and client.is_down:
                QTimer.singleShot(30, lambda: self.on_quick_result(result))
                return
            future = self.targeter.select_recent(last['context'], last['text'])
            def ready(future):
                # Deliver through a Qt signal; do not touch the clipboard from the UIA thread.
                ok = not future.exception() and future.result()
                self.sig_quick_result.emit({'restored_selection': bool(ok), 'last': last})
            future.add_done_callback(ready)
        elif 'restored_selection' in result:
            last = result['last']
            if result['restored_selection']:
                self._paste(last['original'], original=last['text'], scope=vocabulary_scope(last['context']))
            else:
                self.review_text(last['text'], last['original'], 'Original retained; the destination changed. Review before pasting.')



    def on_writer(self, status):
        self.writer_status = status
        self.window.writing.status.setText(status)

    def review_text(self, source, result="", message="", scope='global'):
        self.window.scratchpad.present(source, result, message, scope=scope)
        self.window.show_page(self.window.stack.indexOf(self.window.scratchpad))
        self.show_window()


    def show_window(self) -> None:
        self.window.setWindowState(
            (self.window.windowState() & ~Qt.WindowState.WindowMinimized) | Qt.WindowState.WindowActive
        )
        self.window.show()
        self.window.showNormal()
        self.window.raise_()
        self.window.activateWindow()
        try:
            hwnd = int(self.window.winId())
            ctypes.windll.user32.SetForegroundWindow(hwnd)
        except Exception:
            pass
        self.window.refresh_current()

    def notify_hidden(self) -> None:
        if not getattr(self, "_told_hidden", False):
            self._told_hidden = True
            self.tray.showMessage(
                "Herro is still listening for your key",
                f"Hold {self.hotkey.hotkey.label} to dictate. Quit from the tray icon.",
                app_icon(), 3500,
            )

    def set_paused(self, paused: bool) -> None:
        self.hotkey.enabled = not paused
        if self.command_hotkey:
            self.command_hotkey.enabled = not paused
        for client in self._quick_clients.values():
            client.enabled = not paused
        if paused and self._correction_toast:
            self._correction_toast.cancel()
        if paused:
            self._watch = None
        if paused and self._recording:
            self.on_cancel(True)

    def update_settings(self, **changes) -> None:
        old = self.settings
        changes.update(ai_editing=False, preload_rewriter=False, command_hotkey="")
        if 'quick_shortcuts' in changes:
            changes['quick_shortcuts'] = {k: v for k, v in changes['quick_shortcuts'].items() if k == 'restore'}
        proposed = replace(old, **changes)
        specs = [proposed.hotkey, proposed.command_hotkey, *proposed.quick_shortcuts.values()]
        keys = [Hotkey.parse(spec).keys for spec in specs if spec]
        if len(set(keys)) != len(keys):
            raise ValueError('Each dictation and restore shortcut must be different.')
        self.settings = proposed
        self.settings.save()
        if self.settings.appearance != old.appearance:
            apply_appearance(self.settings.appearance)
            self.window.refresh_appearance()
        if self.settings.hotkey != old.hotkey:
            self.hotkey.set_hotkey(self.settings.hotkey)
            self._update_tray_tip()
        if not self.settings.learn_corrections:
            self._watch = None
            if self._correction_toast:
                self._correction_toast.cancel()
        if self.settings.quick_shortcuts != old.quick_shortcuts:
            for client in self._quick_clients.values():
                client.stop()
            self._quick_clients.clear()
            self._start_quick_clients()
        if (self.settings.device != old.device or self.settings.speech_model != old.speech_model
                or self.settings.speech_language != old.speech_language):
            self.load_engine()
        if self.settings.keep_mic_warm != old.keep_mic_warm:
            self.recorder.warm_seconds = MIC_WARM_SECONDS if self.settings.keep_mic_warm else 0
            if not self.settings.keep_mic_warm:
                self.recorder.close()
        if self.settings.microphone != old.microphone:
            self.recorder.close()  # reopen on the new device at the next dictation
        if self.settings.launch_at_login != old.launch_at_login:
            try:
                set_launch_at_login(self.settings.launch_at_login)
            except OSError:
                log.exception("could not update launch-at-login")

    def quit(self) -> None:
        self.quitting = True
        if self._correction_toast:
            self._correction_toast.cancel()
        self.recorder.close()
        self.muter.restore_now()
        self.hotkey.stop()
        if self.command_hotkey:
            self.command_hotkey.stop()
        for client in self._quick_clients.values():
            client.stop()
        self._jobs.put(None)
        self.recorder.cancel()
        self.store.close()
        self.tray.hide()
        self.qapp.quit()

    # --- dictation flow ----------------------------------------------------------
    def on_start(self, mode="dictation") -> None:
        log.debug("start")
        if self._recording:
            return
        self._recording_mode = mode
        self._target_app = inject.foreground_app()
        # Work out where the text should go while you talk, from where the pointer is now.
        self._target = self.targeter.resolve(*cursor_pos()) if self.settings.smart_target and mode == "dictation" else None
        self._watch = None
        self._context = self.targeter.writing_context(self._target, richer=self.settings.ai_context and self.settings.richer_context) if self.settings.ai_context or mode == "command" else None
        try:
            self.recorder.start(self.settings.microphone)
        except Exception as exc:  # noqa: BLE001
            log.exception("microphone failed")
            (self.command_hotkey if mode == "command" else self.hotkey).reset()
            self._fail(f"Microphone unavailable: {exc}"[:80])
            return
        self._recording = True
        self._feedback = False
        self._session += 1
        session = self._session
        QTimer.singleShot(FEEDBACK_DELAY_MS, lambda: self._show_listening(session))

    def _show_listening(self, session: int, locked: bool = False) -> None:
        if not self._recording or session != self._session:
            return
        self.hud.listening(locked, command=self._recording_mode == "command")
        if not self._feedback:
            if self.settings.sounds:
                audio.play("start")
            if self.settings.mute_audio:
                self.muter.mute_others()
        self._feedback = True

    def on_lock(self) -> None:
        log.debug("lock")
        if self._recording:
            self._show_listening(self._session, locked=True)

    def on_cancel(self, quiet: bool) -> None:
        log.debug("cancel quiet=%s", quiet)
        if not self._recording:
            return
        self._recording = False
        self.muter.restore()
        self.recorder.cancel()
        if quiet:
            self.hud.hide_now()
        else:
            self.hud.message("Cancelled", 900)

    def on_stop(self, mode="dictation") -> None:
        log.debug("stop recording=%s", self._recording)
        if not self._recording or self._recording_mode != mode:
            return
        self._recording = False
        self.muter.restore()
        clip, sr = self.recorder.stop()
        peak = self.recorder.peak
        seconds = len(clip) / sr if sr else 0
        if self.settings.sounds and self._feedback:
            audio.play("stop")
        if seconds < MIN_SECONDS:
            self.hud.hide_now()
            return
        if peak < SILENCE_RMS:
            self._fail("No sound from the microphone")
            return
        if not self.engine.ready.is_set():
            self.hud.message("Model still loading, one moment…", 2500)
        else:
            self.hud.working()
        self._jobs.put((clip, sr, seconds, time.monotonic(), self._target_app, self._target,
                        self._context, mode, replace(self.settings)))

    def _worker(self) -> None:
        while True:
            job = self._jobs.get()
            if job is None:
                return
            clip, sr, seconds, queued_at, app, target_future, context_future, mode, settings = job
            t = time.perf_counter()
            try:
                # Measured here so the per-frame scan stays off the UI thread.
                speech = audio.speech_seconds(clip, sr)
                if speech < MIN_SPEECH_SECONDS:
                    log.info("%.1fs held but only %.2fs of speech: ignored", seconds, speech)
                    self.sig_result.emit({"nothing": True})
                    continue
                if time.monotonic() - queued_at > STALE_SECONDS:
                    log.warning("dropping a dictation queued %.0fs ago", time.monotonic() - queued_at)
                    self.sig_result.emit({"stale": True})
                    continue
                raw = self.engine.transcribe(clip, sr)
                target = None
                if target_future is not None:
                    try:
                        target = target_future.result(timeout=2)
                    except Exception:  # noqa: BLE001 - fall back to pasting into the current focus
                        log.warning("no text-field target (search failed or timed out)")
                if target is not None:
                    app = target.app or app
                    log.info("target: %s in %s", target.reason, app)
                context = WritingContext(app=app)
                if context_future is not None:
                    try:
                        context = context_future.result(timeout=1) or context
                    except Exception:
                        log.warning("no writing context available")
                context.app = context.app or app
                entries = self.store.dictionary_for(vocabulary_scope(context)) if hasattr(self.store, 'dictionary_for') else self.store.dictionary()
                edited = self.writing.process(raw, settings, entries, self.store.snippets(), context, speech)
                text, warning = edited.text, edited.warning
                ai_seconds = 0
                result = {"raw": raw, "text": text, "latency": time.perf_counter() - t,
                          "seconds": seconds, "speech": speech, "app": app, "target": target,
                          "context": context, "mode": mode, "warning": warning, "settings": settings,
                          "ai_seconds": ai_seconds}
                if time.monotonic() - queued_at > STALE_SECONDS:
                    result["settings"] = replace(settings, auto_paste=False)
                    result["warning"] = "Delayed dictation kept in Scratchpad for review"
            except Exception as exc:  # noqa: BLE001
                log.exception("transcription failed")
                result = {"error": str(exc), "mode": mode}
            self.sig_result.emit(result)

    def on_result(self, result: dict) -> None:
        if self.quitting:
            return
        if result.get("nothing"):
            self.hud.message("Didn't catch that", 1400)
            return
        if result.get("stale"):
            self._fail("Skipped a dictation that waited too long")
            return
        if "error" in result:
            prefix = "Voice edit" if result.get("mode") == "command" else "Dictation"
            self._fail(f"{prefix} could not finish: {result['error']}"[:110])
            return
        raw = result["raw"]
        text = result["text"]
        if result.get("warning"):
            self.on_writer(result["warning"])
        log.info("%.1fs audio (%.1fs speech) → %.2fs: %r", result["seconds"], result.get("speech") or 0,
                 result["latency"], text)
        if not text:
            self.hud.message("Didn't catch that", 1400)
            return
        try:
            self.store.add_history(raw, text, result["seconds"], result["latency"], result["app"],
                                   result.get("speech"))
        except Exception:  # noqa: BLE001 - a storage problem must never cost you the dictation
            log.exception("could not save this dictation to the history")
        if result["settings"].auto_paste and self.settings.auto_paste:
            self._paste_when_key_released(text, result["target"], original=raw,
                                          scope=vocabulary_scope(result.get('context') or WritingContext(app=result.get('app', ''))))
        else:
            self.hud.hide_now()
            self.review_text(raw, text, result.get("warning") or "Dictation ready for review.")
        if self.window.isVisible():
            self.window.refresh_current()


    def _paste_when_key_released(self, text: str, target, waited: int = 0, original=None, scope=None) -> None:
        # Pasting while a modifier hotkey is still down would turn Ctrl+V into e.g. Ctrl+Alt+V.
        if self.hotkey.is_down and waited < 3000:
            QTimer.singleShot(30, lambda: self._paste_when_key_released(text, target, waited + 30, original, scope))
            return
        self.hud.hide_now()
        if target is None or target.keep_focus or self._recording:
            # No better target, or a new dictation already started: paste into the current focus.
            self._fit_and_paste(text, original, scope)
            return
        future = self.targeter.activate(target)
        started = time.monotonic()

        def check():
            if not future.done() and time.monotonic() - started < 1.5:
                QTimer.singleShot(15, check)
                return
            try:
                moved = future.result(timeout=0) or ""
            except Exception:  # noqa: BLE001 - includes timing out; paste where focus is
                moved = ""
            if moved == "field":
                # Herro focused this field itself; its text may be all selected. Append instead.
                inject.caret_to_end()
                QTimer.singleShot(60, lambda: self._fit_and_paste(text, original, scope))
            else:
                self._fit_and_paste(text, original, scope)

        check()

    def _fit_and_paste(self, text: str, original=None, scope=None) -> None:
        """Match the text to what's around the caret (capitals, punctuation, spacing), then paste."""
        trailing = self.settings.trailing_space
        if not self.settings.match_context:
            self._paste(fit(text, None, trailing), original=original, scope=scope)
            return
        try:
            keep = {e.word.split()[0] for e in self.store.dictionary() if e.word.split()}
        except Exception:  # noqa: BLE001 - paste even if the dictionary can't be read
            log.exception("could not read the dictionary")
            keep = set()
        future = self.targeter.prepare(text, trailing, keep)
        started = time.monotonic()

        def check():
            if not future.done() and time.monotonic() - started < 0.3:
                QTimer.singleShot(10, check)
                return
            try:
                fitted = future.result(timeout=0)
            except Exception:  # noqa: BLE001 - includes timing out
                fitted = None
            self._paste(fitted if fitted is not None else fit(text, None, trailing), original=original, scope=scope)

        check()

    def _paste(self, text: str, original=None, scope=None) -> None:
        if self.quitting:
            return
        log.debug("paste into %s", inject.foreground_app())
        inject.paste(text, self.settings.restore_clipboard)
        if text and original:
            QTimer.singleShot(200, lambda: self.arm_correction_watch(text, original, scope))

    def arm_correction_watch(self, text, original, scope=None):
        if self.quitting or self._recording:
            return
        future = self.targeter.writing_context()
        def ready():
            if not future.done():
                QTimer.singleShot(20, ready)
                return
            try:
                context = future.result()
            except Exception:
                return
            if not context or context.protected or not context.before.endswith(text):
                return
            if scope and scope != context.app:
                context.site = scope
            self._last_paste = {'text': text, 'original': original, 'context': context}
            if self.settings.learn_corrections and len(text) <= 1000:
                self._watch = {'context': context, 'text': text, 'prefix': context.before[:-len(text)],
                               'suffix': context.after, 'started': time.monotonic()}
        ready()

    def watch_correction(self):
        watch = self._watch
        if not watch or self.quitting or time.monotonic() - watch['started'] > 45:
            self._watch = None
            return
        if self._watch_future is None:
            self._watch_future = self.targeter.writing_context()
            return
        future = self._watch_future
        if not future.done():
            return
        self._watch_future = None
        try:
            context = future.result()
        except Exception:
            self._watch = None
            return
        snapshot = watch['context']
        if not context or context.protected or (context.hwnd, context.focus_id) != (snapshot.hwnd, snapshot.focus_id):
            self._watch = None
            return
        content = context.before + context.selected + context.after
        prefix, suffix = watch['prefix'], watch['suffix']
        if not content.startswith(prefix) or (suffix and not content.endswith(suffix)):
            self._watch = None
            return
        edited = content[len(prefix):len(content)-len(suffix) if suffix else len(content)]
        pair = correction_pair(watch['text'], edited)
        if pair:
            if watch.get('last_edit') != edited:
                watch['last_edit'], watch['changed_at'] = edited, time.monotonic()
                return
            if time.monotonic() - watch['changed_at'] < 1.2:
                return
            self._watch = None
            self.propose_correction(*pair, scope=vocabulary_scope(snapshot))
        else:
            watch.pop('last_edit', None)

    def propose_correction(self, old, new, scope='global'):
        if self.quitting or not self.settings.learn_corrections or not self.store.correction_allowed(scope, old, new):
            return
        if self._correction_toast:
            self._correction_toast.cancel()
        def accept():
            if not self.quitting and self.settings.learn_corrections:
                self.store.remember_correction(scope, old, new)
        self._correction_toast = CorrectionToast(old, new, scope, int(self.settings.learning_countdown), accept,
                                                lambda: self.store.deny_correction(scope, old, new))
        self._correction_toast.show_countdown()

    def _fail(self, message: str) -> None:
        self.muter.restore()
        if self.settings.sounds:
            audio.play("error")
        self.hud.message(message, 2600)


def _already_running() -> bool:
    sock = QLocalSocket()
    sock.connectToServer(INSTANCE_KEY)
    if sock.waitForConnected(300):
        try:
            ctypes.windll.user32.AllowSetForegroundWindow(-1)
        except Exception:
            pass
        sock.write(b"show")
        sock.flush()
        sock.waitForBytesWritten(300)
        sock.disconnectFromServer()
        return True
    return False


def main() -> int:
    # Share profile ownership with Rust. The Qt local server below still covers
    # older legacy versions that were already running before this migration.
    from .__main__ import acquire_instance

    instance_guard = acquire_instance(DB_PATH.parent)
    if instance_guard is None:
        return 0
    try:
        return _legacy_main(instance_guard)
    finally:
        instance_guard.close()


def _legacy_main(instance_guard) -> int:
    # Load comtypes on this (future Qt, single-threaded COM) thread before any worker thread does:
    # comtypes initializes COM in whichever thread imports it first, and the worker threads use
    # multithreaded COM.
    os.environ["HF_HUB_OFFLINE"] = "1"
    os.environ["HF_HUB_DISABLE_TELEMETRY"] = "1"
    import comtypes  # noqa: F401

    setup_logging()
    setup_crash_reporting()
    log.info("launching (pid %s, args %s)", os.getpid(), sys.argv[1:])
    # Give Herro its own taskbar identity so Windows shows Herro's icon, not Python's.
    try:
        ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID("Herro.Dictation")
    except (AttributeError, OSError):
        pass
    qapp = QApplication(sys.argv)
    qapp.setApplicationName("Herro")
    qapp.setQuitOnLastWindowClosed(False)
    if _already_running():
        log.info("Herro is already running; signaled existing instance and exiting")
        return 0
    QLocalServer.removeServer(INSTANCE_KEY)
    server = QLocalServer()
    if not server.listen(INSTANCE_KEY):
        log.warning("could not bind single-instance server %s", INSTANCE_KEY)

    qapp.setStyle(QStyleFactory.create("Fusion"))
    qapp.setWindowIcon(app_icon())
    apply_appearance(Settings.load().appearance)
    qapp.styleHints().colorSchemeChanged.connect(lambda _: apply_appearance())

    herro = HerroApp(qapp)

    def on_new_connection():
        client = server.nextPendingConnection()
        if client:
            client.readyRead.connect(client.readAll)
            client.disconnected.connect(client.deleteLater)
        herro.show_window()

    server.newConnection.connect(on_new_connection)
    show_timer = QTimer(qapp)
    show_timer.setInterval(200)
    show_timer.timeout.connect(lambda: herro.show_window() if instance_guard.take_show_request() else None)
    show_timer.start()
    if "--background" not in sys.argv:
        herro.show_window()
    log.info("Herro started")
    return qapp.exec()
