"""Application controller: wires hotkey → microphone → Parakeet → cleanup → paste."""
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
from .cleanup import clean
from .context import fit
from .config import DB_PATH, Settings, set_launch_at_login, setup_crash_reporting, setup_logging
from .engine import Engine
from .hotkey_host import HotkeyClient
from .hud import Hud
from .mute import AudioMuter
from .store import Store
from .target import Targeter, cursor_pos
from .theme import app_icon, palette, stylesheet
from .ui import MainWindow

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

    def __init__(self, qapp: QApplication):
        super().__init__()
        self.qapp = qapp
        self.settings = Settings.load()
        self.store = Store(DB_PATH)
        self.engine = Engine()
        self.engine_status = "Loading speech model…"
        self.recorder = audio.Recorder()
        self.recorder.warm_seconds = MIC_WARM_SECONDS if self.settings.keep_mic_warm else 0
        self.hud = Hud(lambda: self.recorder.level)
        self.targeter = Targeter()
        self.muter = AudioMuter()
        self._target_app = ""
        self._target = None
        self._jobs: queue.Queue = queue.Queue()
        self._recording = False
        self._feedback = False
        self._session = 0
        self.quitting = False

        # The keyboard hook lives in a helper process so this process can never stall it.
        self.hotkey = HotkeyClient(
            self.settings.hotkey, self.sig_start.emit, self.sig_stop.emit, self.sig_cancel.emit, self.sig_lock.emit
        )
        self.window = MainWindow(self)
        self._setup_tray()

        for sig, slot in [
            (self.sig_start, self.on_start), (self.sig_stop, self.on_stop), (self.sig_cancel, self.on_cancel),
            (self.sig_lock, self.on_lock), (self.sig_result, self.on_result), (self.sig_engine, self.on_engine),
        ]:
            sig.connect(slot)

        self.hotkey.start()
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

        def run():
            try:
                status = f"Ready · {self.engine.load(device)}"
            except Exception as exc:  # noqa: BLE001
                status = f"Model failed to load: {exc}"
            if not self.quitting:
                self.sig_engine.emit(status)

        threading.Thread(target=run, name="herro-loader", daemon=True).start()

    def on_engine(self, status: str) -> None:
        self.engine_status = status
        self.window.set_status(status)
        self._update_tray_tip()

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
        if paused and self._recording:
            self.on_cancel(True)

    def update_settings(self, **changes) -> None:
        old = self.settings
        self.settings = replace(old, **changes)
        self.settings.save()
        if self.settings.hotkey != old.hotkey:
            self.hotkey.set_hotkey(self.settings.hotkey)
            self._update_tray_tip()
        if self.settings.device != old.device:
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
        self.recorder.close()
        self.muter.restore_now()
        self.hotkey.stop()
        self.recorder.cancel()
        self.tray.hide()
        self.qapp.quit()

    # --- dictation flow ----------------------------------------------------------
    def on_start(self) -> None:
        log.debug("start")
        self._target_app = inject.foreground_app()
        # Work out where the text should go while you talk, from where the pointer is now.
        self._target = self.targeter.resolve(*cursor_pos()) if self.settings.smart_target else None
        try:
            self.recorder.start(self.settings.microphone)
        except Exception as exc:  # noqa: BLE001
            log.exception("microphone failed")
            self.hotkey.reset()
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
        self.hud.listening(locked)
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

    def on_stop(self) -> None:
        log.debug("stop recording=%s", self._recording)
        if not self._recording:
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
        self._jobs.put((clip, sr, seconds, time.monotonic(), self._target_app, self._target))

    def _worker(self) -> None:
        while True:
            clip, sr, seconds, queued_at, app, target_future = self._jobs.get()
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
                latency = time.perf_counter() - t
                target = None
                if target_future is not None:
                    try:
                        target = target_future.result(timeout=2)
                    except Exception:  # noqa: BLE001 - fall back to pasting into the current focus
                        log.warning("no text-field target (search failed or timed out)")
                if target is not None:
                    app = target.app or app
                    log.info("target: %s in %s", target.reason, app)
                result = {"raw": raw, "latency": latency, "seconds": seconds, "speech": speech,
                          "app": app, "target": target}
            except Exception as exc:  # noqa: BLE001
                log.exception("transcription failed")
                result = {"error": str(exc)}
            self.sig_result.emit(result)

    def on_result(self, result: dict) -> None:
        if result.get("nothing"):
            self.hud.message("Didn't catch that", 1400)
            return
        if result.get("stale"):
            self._fail("Skipped a dictation that waited too long")
            return
        if "error" in result:
            self._fail(f"Transcription failed: {result['error']}"[:80])
            return
        raw = result["raw"]
        text = clean(raw, self.store.dictionary(), self.settings.remove_fillers, result.get("speech"))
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
        self._paste_when_key_released(text, result["target"])
        if self.window.isVisible():
            self.window.refresh_current()

    def _paste_when_key_released(self, text: str, target, waited: int = 0) -> None:
        # Pasting while a modifier hotkey is still down would turn Ctrl+V into e.g. Ctrl+Alt+V.
        if self.hotkey.is_down and waited < 3000:
            QTimer.singleShot(30, lambda: self._paste_when_key_released(text, target, waited + 30))
            return
        self.hud.hide_now()
        if target is None or target.keep_focus or self._recording:
            # No better target, or a new dictation already started: paste into the current focus.
            self._fit_and_paste(text)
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
                QTimer.singleShot(60, lambda: self._fit_and_paste(text))
            else:
                self._fit_and_paste(text)

        check()

    def _fit_and_paste(self, text: str) -> None:
        """Match the text to what's around the caret (capitals, punctuation, spacing), then paste."""
        trailing = self.settings.trailing_space
        if not self.settings.match_context:
            self._paste(fit(text, None, trailing))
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
            self._paste(fitted if fitted is not None else fit(text, None, trailing))

        check()

    def _paste(self, text: str) -> None:
        log.debug("paste into %s", inject.foreground_app())
        inject.paste(text, self.settings.restore_clipboard)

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
    # Load comtypes on this (future Qt, single-threaded COM) thread before any worker thread does:
    # comtypes initializes COM in whichever thread imports it first, and the worker threads use
    # multithreaded COM.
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
    qapp.setStyleSheet(stylesheet(palette()))
    qapp.styleHints().colorSchemeChanged.connect(lambda _: qapp.setStyleSheet(stylesheet(palette())))

    herro = HerroApp(qapp)

    def on_new_connection():
        client = server.nextPendingConnection()
        if client:
            client.readyRead.connect(client.readAll)
            client.disconnected.connect(client.deleteLater)
        herro.show_window()

    server.newConnection.connect(on_new_connection)
    if "--background" not in sys.argv:
        herro.show_window()
    log.info("Herro started")
    return qapp.exec()
