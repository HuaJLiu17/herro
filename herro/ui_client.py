"""Qt presentation process for the Rust Herro application.

This module does not own capture, recognition, text transformation, database
writes, desktop input, or correction countdown decisions. Its caches are view
state; Rust remains authoritative for every persistent or automatic action.
"""
from __future__ import annotations

import argparse
from concurrent.futures import Future
import logging
import os
from pathlib import Path
import sys
from types import SimpleNamespace

from PySide6.QtCore import QObject, QTimer, Signal
from PySide6.QtGui import QAction
from PySide6.QtWidgets import QApplication, QMenu, QStyleFactory, QSystemTrayIcon

from .rust_bridge import RustBridge

log = logging.getLogger(__name__)


def _record(value):
    return SimpleNamespace(**value) if isinstance(value, dict) else value


class StoreView(QObject):
    """Nonblocking cache that matches the existing widgets' read interface."""
    changed = Signal()

    def __init__(self, app):
        super().__init__(app)
        self.app = app
        self._cache = {}
        self._loading = set()
        self._dirty = set()

    def seed(self, values):
        for name in ('stats', 'dictionary', 'snippets', 'learned_terms'):
            if name in values:
                self._cache[(name, '')] = values[name]
                self._dirty.discard((name, ''))
        if 'history' in values:
            self._cache[('history', '')] = values['history']
            self._dirty.discard(('history', ''))

    def invalidate(self):
        self._dirty.update(self._cache)
        self.changed.emit()

    def _get(self, method, arguments=None, default=None, key=''):
        cache_key = (method, key)
        if (cache_key not in self._cache or cache_key in self._dirty) and cache_key not in self._loading:
            self._loading.add(cache_key)

            def done(value):
                self._loading.discard(cache_key)
                self._dirty.discard(cache_key)
                self._cache[cache_key] = value
                # Search results are bounded view caches, not a second history
                # database. Keep the current few queries only.
                history_keys = [item for item in self._cache if item[0] == 'history']
                for old in history_keys[:-8]:
                    self._cache.pop(old, None)
                    self._dirty.discard(old)
                self.changed.emit()

            def failed(error):
                self._loading.discard(cache_key)
                self.app.report_error(error)

            self.app.request('store.' + method, arguments or {}, done, failed)
        return self._cache.get(cache_key, default)

    def stats(self):
        return self._get('stats', default={'sessions': 0, 'words': 0, 'wpm': 0, 'saved_min': 0}) or {}

    def history(self, query='', limit=300):
        result = []
        for row in self._get('history', {'query': query, 'limit': limit}, [], key=query) or []:
            value = dict(row)
            value.setdefault('speech', None)
            value.setdefault('corrected', value.get('raw', '').strip() != value.get('text', '').strip())
            result.append(_record(value))
        return result

    def dictionary(self):
        return [_record(row) for row in self._get('dictionary', default=[]) or []]

    def snippets(self):
        return [_record(row) for row in self._get('snippets', default=[]) or []]

    def learned_terms(self):
        rows = self._get('learned_terms', default=[]) or []
        return [(row['id'], row['scope'], row['word'], row['alias']) if isinstance(row, dict) else tuple(row)
                for row in rows]

    def _mutate(self, method, arguments):
        def done(_):
            self.invalidate()
            # Mutating a hidden page still reconciles its lightweight data;
            # only widget work is deferred. Keep the existing async Store view
            # contract for callers that save and then read their updated entry.
            if method in ('save_snippet', 'delete_snippet'):
                self.snippets()
            elif method in ('upsert_word', 'delete_word'):
                self.dictionary()
            elif method == 'forget_term':
                self.learned_terms()
        return self.app.request('store.' + method, arguments, done, self.app.report_error)

    def upsert_word(self, word, sounds_like):
        return self._mutate('upsert_word', {'word': word, 'sounds_like': sounds_like})

    def delete_word(self, entry_id):
        return self._mutate('delete_word', {'entry_id': entry_id})

    def delete_history(self, item_id):
        return self._mutate('delete_history', {'item_id': item_id})

    def clear_history(self):
        return self._mutate('clear_history', {})

    def save_snippet(self, trigger, text, entry_id=None):
        return self._mutate('save_snippet', {'trigger': trigger, 'text': text, 'entry_id': entry_id})

    def delete_snippet(self, entry_id):
        return self._mutate('delete_snippet', {'entry_id': entry_id})

    def forget_term(self, term_id):
        return self._mutate('forget_term', {'term_id': term_id})


class HookView:
    def __init__(self, app, action='dictation'):
        self.app = app
        self.action = action
        self._enabled = True
        self.is_down = False
        self._capture_callback = None

    @property
    def hotkey(self):
        from .hotkey import Hotkey
        spec = (self.app.settings.hotkey if self.action == 'dictation'
                else self.app.settings.quick_shortcuts.get(self.action, ''))
        return Hotkey.parse(spec or '163')

    @property
    def enabled(self):
        return self._enabled

    @enabled.setter
    def enabled(self, value):
        self._enabled = bool(value)
        self.app.bridge.notify('hook.enabled', {'action': self.action, 'enabled': self._enabled,
                                              'value': self._enabled})

    def capture(self, callback):
        self._capture_callback = callback
        self.app.request('hook.capture', {'action': self.action}, on_error=self.app.report_error)

    def cancel_capture(self):
        self._capture_callback = None
        self.app.bridge.notify('hook.cancel_capture', {'action': self.action})

    def reset(self):
        self.app.bridge.notify('hook.reset', {'action': self.action})


class TargetView:
    def __init__(self, app):
        self.app = app

    def ordinary_words(self, words):
        return self.app.request('windows.ordinary_words', {'words': list(words)})


class RustViewApp(QObject):
    rust_mode = True

    def __init__(self, qapp, bridge, profile, *, background=False):
        super().__init__()
        self.qapp = qapp
        self.bridge = bridge
        self.profile = Path(profile)
        self._background = background
        self.quitting = False
        self._recording = False
        self._quick_busy = False
        self._level = 0.0
        self._correction_toast = None
        self._correction_id = None
        self._notified_hidden = False
        self._ready = False
        self.window = None
        self.tray = None
        self._microphones = []
        self.engine_status = 'Connecting to speech engine…'
        self.writer_status = 'Standard local cleanup; no writing model'
        from .config import Settings
        self.settings = Settings()
        self.store = StoreView(self)
        self.hotkey = HookView(self)
        self.command_hotkey = None
        self._quick_clients = {'restore': HookView(self, 'restore')}
        self.targeter = TargetView(self)
        self.bridge.event.connect(self.on_event)
        self.bridge.disconnected.connect(self.on_disconnected)
        self.store.changed.connect(self.refresh_views)
        self._heartbeat = QTimer(self, interval=500, timeout=self.heartbeat)
        self._heartbeat.start()
        QTimer.singleShot(0, self.bootstrap)

    def request(self, operation, arguments=None, callback=None, on_error=None, **kwargs):
        if operation == 'accuracy.compare':
            # A deliberately saved corpus can include many long recordings and
            # two cold model loads. Core liveness, not a short form timeout,
            # governs that explicit comparison.
            kwargs.setdefault('timeout', 7200)
        return self.bridge.request(operation, arguments, callback, on_error, **kwargs)

    def bootstrap(self):
        self.request('settings.get', {}, self.apply_settings, self.report_error)
        self.request('audio.input_devices', {}, self.apply_microphones, self.report_error)
        # Start the view fetches without waiting on Qt's thread. A supplied state
        # event can satisfy these caches before the responses arrive.
        self.store.stats()
        self.store.history()
        self.store.dictionary()
        self.store.snippets()
        self.store.learned_terms()

    def apply_settings(self, value):
        if isinstance(value, dict) and isinstance(value.get('settings'), dict):
            value = value['settings']
        if not isinstance(value, dict):
            self.report_error('Application core returned invalid settings')
            return
        from .config import Settings
        from dataclasses import fields
        known = {item.name for item in fields(Settings)}
        self.settings = Settings(**{key: setting for key, setting in value.items() if key in known})
        from .theme import apply_appearance
        apply_appearance(self.settings.appearance)
        if not self._ready:
            self.build_interface()
        else:
            self.window.refresh_appearance()
            self.update_tray_tip()
            if self.window.stack.currentIndex() == 2:
                self.window.settings.refresh()
            elif self.window.stack.currentIndex() == 3:
                self.window.writing.refresh()
            self.refresh_views()

    def build_interface(self):
        if self._ready:
            return
        from .hud import Hud
        from .theme import app_icon
        from .ui import MainWindow
        self.hud = Hud(lambda: self._level)
        self.window = MainWindow(self)
        self.window.set_status(self.engine_status)
        self.tray = QSystemTrayIcon(app_icon(), self)
        self.menu = QMenu()
        self.menu.addAction(QAction('Open Herro', self.menu, triggered=self.show_window))
        self.pause_action = QAction('Pause dictation', self.menu, checkable=True,
                                   toggled=self.set_paused)
        self.menu.addAction(self.pause_action)
        self.menu.addAction(QAction('Writing tools', self.menu, triggered=lambda: self.review_text('')))
        self.menu.addSeparator()
        self.menu.addAction(QAction('Quit Herro', self.menu, triggered=self.quit))
        self.tray.setContextMenu(self.menu)
        self.tray.activated.connect(lambda reason: self.show_window()
                                   if reason == QSystemTrayIcon.ActivationReason.Trigger else None)
        self._ready = True
        self.update_tray_tip()
        self.tray.show()
        if not self._background:
            self.show_window()

    def apply_microphones(self, value):
        self._microphones = list(value.get('devices', []) if isinstance(value, dict) else value or [])
        if self._ready and self.window.stack.currentIndex() == 2:
            self.window.settings.refresh()

    def input_devices(self):
        return list(self._microphones)

    def update_settings(self, **changes):
        return self.request('settings.update', {'changes': changes}, self.apply_settings, self.report_error)

    def validate_capture(self, keys, callback):
        return self.request('hook.validate_capture', {'keys': list(keys)}, callback, self.report_error)

    def clean_preview(self, text, callback):
        entries = [vars(item) for item in self.store.dictionary()]
        return self.request('text.clean', {'text': text, 'entries': entries,
                                         'remove_fillers': self.settings.remove_fillers}, callback,
                            self.report_error)

    def scratchpad_correction(self, before, after, scope):
        def done(value):
            if not self.window or self.window.scratchpad.output.toPlainText() != after:
                return
            pair = value.get('pair') if isinstance(value, dict) else value
            if isinstance(pair, (tuple, list)) and len(pair) == 2:
                self.propose_correction(pair[0], pair[1], scope)
        self.request('text.correction_pair', {'before': before, 'after': after}, done, self.report_error)

    def propose_correction(self, old, new, scope='global'):
        self.request('learning.propose', {'old': old, 'new': new, 'scope': scope},
                     on_error=self.report_error)

    def set_paused(self, paused):
        self.request('app.pause', {'paused': bool(paused)}, on_error=self.report_error)
        if paused:
            self.cancel_correction()

    def heartbeat(self):
        if not self._ready:
            return
        self.bridge.notify('app.heartbeat', {'visible': bool(self.window and self.window.isVisible())})

    def show_window(self):
        if not self._ready:
            self._background = False
            return
        self.window.refresh_current()
        if self.window.stack.currentIndex() == 3:
            self.window.writing.refresh_learned()
        self.window.show()
        self.window.raise_()
        self.window.activateWindow()

    def notify_hidden(self):
        if self.tray and not self._notified_hidden:
            self._notified_hidden = True
            self.tray.showMessage('Herro is still running', 'Use the tray icon to open Herro or quit.',
                                  QSystemTrayIcon.MessageIcon.Information, 2500)

    def review_text(self, source, result='', message='', scope='global'):
        if not self._ready:
            return
        self.window.scratchpad.present(source, result, message, scope)
        self.window.show_page(5)
        self.show_window()

    def refresh_views(self):
        if not self._ready:
            return
        if not self.window.isVisible():
            # Keep the lightweight view data current while Herro is in the
            # tray. Rebuilding hundreds of hidden history widgets after every
            # dictation wastes CPU; the page reconciles its full cache on show.
            self.store.stats()
            self.store.history()
            return
        self.window.refresh_current()
        if self.window.stack.currentIndex() == 3:
            self.window.writing.refresh_learned()

    def report_error(self, message):
        text = str(message)
        log.error('Herro interface request failed: %s', text)
        if self.window:
            self.window.set_status(text)

    def update_tray_tip(self):
        if self.tray:
            self.tray.setToolTip(f'Herro: hold {self.hotkey.hotkey.label} to dictate\n{self.engine_status}')

    def cancel_correction(self):
        if self._correction_toast:
            self._correction_toast.cancel()
            self._correction_toast = None
        self._correction_id = None

    def show_correction(self, data):
        if not isinstance(data, dict):
            self.cancel_correction()
            return
        offer_id = data.get('id', data.get('offer_id'))
        if data.get('state') in ('accepted', 'denied', 'cancelled', 'expired', 'closed') or data.get('done'):
            self.cancel_correction()
            return
        remaining = float(data.get('remaining', data.get('seconds', self.settings.learning_countdown)))
        if offer_id == self._correction_id and self._correction_toast:
            self._correction_toast.set_remaining(remaining, data.get('total'))
            return
        if not data.get('old') or not data.get('new'):
            return
        self.cancel_correction()
        self._correction_id = offer_id
        from .learning_ui import CorrectionToast

        def action(operation):
            self.request('learning.' + operation, {'id': offer_id},
                         lambda _: self.store.invalidate(), self.report_error)

        self._correction_toast = CorrectionToast(
            data['old'], data['new'], data.get('scope', 'global'),
            float(data.get('total', self.settings.learning_countdown)),
            lambda: action('accept'), lambda: action('deny'), remote=True,
            heartbeat=lambda visible: self.bridge.notify('learning.heartbeat',
                                                         {'id': offer_id, 'visible': visible}))
        self._correction_toast.set_remaining(remaining)
        self._correction_toast.show_countdown()

    def on_event(self, event, data):
        if event == 'state' and isinstance(data, dict):
            self.store.seed(data)
            if 'settings' in data:
                self.apply_settings(data['settings'])
            if 'microphones' in data:
                self.apply_microphones(data['microphones'])
            if 'engine_status' in data:
                self.on_event('engine', data['engine_status'])
            if self._ready:
                if 'paused' in data:
                    self.pause_action.blockSignals(True)
                    self.pause_action.setChecked(bool(data['paused']))
                    self.pause_action.blockSignals(False)
                self.refresh_views()
        elif event in ('engine', 'engine_status'):
            self.engine_status = str(data.get('status', data.get('message', '')) if isinstance(data, dict) else data)
            if self.window:
                self.window.set_status(self.engine_status)
            self.update_tray_tip()
        elif event in ('status', 'error', 'message'):
            message = data.get('message', data.get('text', '')) if isinstance(data, dict) else str(data)
            if self.window:
                self.window.set_status(message)
            if self._ready and (event in ('error', 'message') or isinstance(data, dict) and data.get('hud')):
                self.hud.message(message, int(data.get('ms', 1800)) if isinstance(data, dict) else 1800)
        elif event in ('recording', 'dictation') and isinstance(data, dict):
            self._level = float(data.get('level', self._level))
            self._recording = bool(data.get('recording', data.get('active', False)))
            self.hotkey.is_down = bool(data.get('held', self.hotkey.is_down))
            if self._ready:
                mode = data.get('mode', '')
                if self._recording:
                    # The core owns the modifier-tap feedback delay. Initial
                    # capture events do not flash the pill before that gate.
                    if data.get('feedback', False) or data.get('locked', False):
                        self.hud.listening(bool(data.get('locked', False)))
                elif mode in ('working', 'processing') or data.get('processing'):
                    self.hud.working()
                else:
                    self.hud.hide_now()
        elif event == 'level':
            self._level = float(data.get('level', 0) if isinstance(data, dict) else data)
        elif event == 'working' and self._ready:
            if bool(data.get('active', data.get('working', False)) if isinstance(data, dict) else data):
                self.hud.working()
            else:
                self.hud.hide_now()
        elif event == 'input_sent' and self._ready:
            self.hud.hide_now()
        elif event == 'review' and isinstance(data, dict):
            self.review_text(data.get('raw', data.get('source', '')), data.get('text', data.get('result', '')),
                             data.get('message', data.get('warning', '')), data.get('scope', 'global'))
        elif event in ('store_changed', 'history_changed', 'dictionary_changed'):
            self.store.invalidate()
        elif event in ('correction', 'learning'):
            self.show_correction(data)
        elif event in ('correction_cancel', 'correction_closed'):
            self.cancel_correction()
        elif event in ('hook_capture', 'capture') and isinstance(data, dict):
            callback = self.hotkey._capture_callback
            if callback:
                callback(tuple(data.get('keys', [])), bool(data.get('done', False)))
        elif event == 'held':
            self.hotkey.is_down = bool(data.get('held') if isinstance(data, dict) else data)
        elif event.startswith('accuracy') and self.window:
            self.window.accuracy.handle_event(event, data)
        elif event in ('show', 'show_window'):
            self.show_window()
        elif event in ('quit', 'shutdown'):
            self.finish_quit()

    def quit(self):
        if self.quitting:
            return
        self.quitting = True
        self.cancel_correction()
        self.request('app.quit', {}, lambda _: self.finish_quit(), lambda _: self.finish_quit())
        # Presentation cleanup may not depend on a core that is already exiting.
        QTimer.singleShot(2000, self.finish_quit)

    def finish_quit(self):
        self.quitting = True
        self._heartbeat.stop()
        self.cancel_correction()
        if self._ready:
            self.hud.hide_now()
            self.tray.hide()
            self.window.close()
        self.bridge.close()
        self.qapp.quit()

    def on_disconnected(self, reason):
        log.error('%s', reason)
        self.finish_quit()


def main(argv=None):
    parser = argparse.ArgumentParser(description='Herro Qt view for its Rust parent')
    parser.add_argument('--profile', type=Path, required=True)
    parser.add_argument('--background', action='store_true')
    args = parser.parse_args(argv)
    os.environ['HERRO_RUST_UI'] = '1'
    os.environ['HERRO_PROFILE'] = str(args.profile.resolve())
    os.environ['HF_HUB_OFFLINE'] = '1'
    os.environ['HF_HUB_DISABLE_TELEMETRY'] = '1'
    # Preserve inherited protocol stdout before any widget/library output. All
    # diagnostics use stderr; the Rust process owns logging and privacy policy.
    protocol_writer = sys.stdout.buffer
    sys.stdout = sys.stderr
    logging.basicConfig(stream=sys.stderr, level=logging.INFO,
                        format='%(asctime)s %(levelname)s %(name)s: %(message)s')
    qapp = QApplication(['Herro'])
    qapp.setApplicationName('Herro')
    qapp.setQuitOnLastWindowClosed(False)
    qapp.setStyle(QStyleFactory.create('Fusion'))
    try:
        import ctypes
        ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID('Herro.Dictation')
    except (AttributeError, OSError):
        pass
    from .theme import app_icon, apply_appearance
    qapp.setWindowIcon(app_icon())
    apply_appearance()
    qapp.styleHints().colorSchemeChanged.connect(lambda _: apply_appearance())
    bridge = RustBridge(writer=protocol_writer)
    view = RustViewApp(qapp, bridge, args.profile, background=args.background)
    qapp.aboutToQuit.connect(bridge.close)
    # Keep the view owner alive for the Qt event loop.
    qapp.herro_view = view
    return qapp.exec()


if __name__ == '__main__':
    raise SystemExit(main())
