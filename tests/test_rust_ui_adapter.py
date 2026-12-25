"""Presentation-boundary checks; no hooks, model, microphone or user profile."""
import io
import json
import os
from dataclasses import asdict

os.environ.setdefault('QT_QPA_PLATFORM', 'offscreen')

import pytest
from PySide6.QtWidgets import QApplication

from herro.config import Settings
from herro.rust_bridge import RustBridge
from herro.ui_client import RustViewApp


@pytest.fixture
def view(tmp_path):
    qapp = QApplication.instance() or QApplication([])
    bridge = RustBridge(io.BytesIO(), io.BytesIO(), autostart=False)
    app = RustViewApp(qapp, bridge, tmp_path / 'profile', background=True)
    calls = []
    settings = asdict(Settings(hotkey='6'))
    dictionary = [{'id': 9, 'word': 'Rust', 'sounds_like': ['rusty']}]
    snippets = []
    history = [{'id': 3, 'created': 1000000.0, 'raw': 'rusty', 'text': 'Rust',
                'duration': 2.0, 'latency': .1, 'app': 'notepad', 'speech': 1.0}]

    def pump():
        for _ in range(20):
            qapp.processEvents()
            if bridge._outgoing.empty():
                break
            while not bridge._outgoing.empty():
                encoded = bridge._outgoing.get_nowait()
                if encoded is None:
                    continue
                request = json.loads(encoded)
                calls.append(request)
                if 'id' not in request:
                    continue
                op, args = request['op'], request['args']
                result = None
                if op == 'settings.get':
                    result = settings
                elif op == 'settings.update':
                    settings.update(args['changes'])
                    result = dict(settings)
                elif op == 'store.stats':
                    result = {'sessions': 1, 'words': 1, 'wpm': 60, 'saved_min': 0}
                elif op == 'store.history':
                    result = history if not args.get('query') or args['query'].lower() in 'rust' else []
                elif op == 'store.dictionary':
                    result = dictionary
                elif op == 'store.snippets':
                    result = list(snippets)
                elif op == 'store.save_snippet':
                    snippets.append({'id': 8, 'trigger': args['trigger'], 'text': args['text']})
                elif op == 'store.learned_terms':
                    result = []
                elif op == 'audio.input_devices':
                    result = ['Test microphone']
                elif op == 'windows.ordinary_words':
                    result = []
                elif op == 'accuracy.list':
                    result = {'cases': [], 'recording': False, 'pending': False}
                elif op == 'text.clean':
                    result = args['text'].replace('rusty', 'Rust')
                elif op == 'hook.validate_capture':
                    result = {'spec': '6', 'error': ''}
                elif op == 'text.correction_pair':
                    result = ['rusty', 'Rust']
                bridge.dispatch_message({'id': request['id'], 'ok': True, 'result': result})
        return calls

    pump()
    yield app, bridge, pump, calls, tmp_path
    app.quitting = True
    app._heartbeat.stop()
    app.cancel_correction()
    if app.window:
        app.hud.hide_now()
        app.tray.hide()
        app.window.close()
    bridge.close()


def test_all_pages_read_async_caches_and_keep_profile_empty(view):
    app, bridge, pump, calls, folder = view
    assert app._ready and app.settings.hotkey == '6'
    for index in range(7):
        app.window.show_page(index)
        pump()
    assert app.store.history()[0].id == 3
    assert app.store.history()[0].corrected
    assert app.store.dictionary()[0].word == 'Rust'
    assert app.input_devices() == ['Test microphone']
    assert not list(folder.rglob('*'))
    assert any(call['op'] == 'accuracy.list' for call in calls)


def test_snippet_save_reports_completion_and_preserves_multiline(view):
    app, bridge, pump, calls, _ = view
    app.window.show_page(4)
    page = app.window.snippets
    page.trigger.setText('my signature')
    page.expansion.setPlainText('Hua\nFacilities')
    page.save()
    assert page.note.text() == 'Saving snippet…'
    assert page.expansion.toPlainText() == 'Hua\nFacilities'
    pump()
    assert page.note.text() == 'Snippet saved locally.'
    assert app.store.snippets()[0].text == 'Hua\nFacilities'


def test_dictionary_preview_and_settings_are_rust_requests(view):
    app, bridge, pump, calls, _ = view
    page = app.window.dictionary
    page.test_in.setText('rusty language')
    pump()
    assert page.test_out.text() == '→ Rust language'
    app.update_settings(writing_style='verbatim')
    assert app.settings.writing_style == 'natural'
    pump()
    assert app.settings.writing_style == 'verbatim'
    assert any(call['op'] == 'text.clean' for call in calls)


def test_remote_countdown_never_accepts_locally_and_reports_visibility(view):
    app, bridge, pump, calls, _ = view
    app.show_correction({'id': 12, 'old': 'rusty', 'new': 'Rust', 'scope': 'notepad',
                         'remaining': .1, 'total': 10})
    panel = app._correction_toast
    assert panel.remote
    panel.set_remaining(0)
    panel.tick()
    pump()
    assert not any(call['op'] == 'learning.accept' for call in calls)
    assert any(call['op'] == 'learning.heartbeat' and call['args']['id'] == 12 for call in calls)
    panel.accept()
    pump()
    assert sum(call['op'] == 'learning.accept' for call in calls) == 1


def test_bridge_matches_responses_and_fails_pending_on_disconnect():
    qapp = QApplication.instance() or QApplication([])
    bridge = RustBridge(io.BytesIO(), io.BytesIO(), autostart=False)
    first = bridge.request('settings.get')
    second = bridge.request('store.stats')
    bridge.dispatch_message({'id': 2, 'ok': True, 'result': {'words': 20}})
    assert second.result() == {'words': 20}
    assert not first.done()
    bridge._disconnect('test parent exited')
    assert isinstance(first.exception(), RuntimeError)
    bridge.close()


def test_failed_snippet_save_keeps_unsaved_text_and_reports_error(view):
    app, bridge, pump, calls, _ = view
    app.window.show_page(4)
    pump()
    page = app.window.snippets
    page.trigger.setText('work signature')
    page.expansion.setPlainText('Unsaved\ntext')
    page.save()
    request = json.loads(bridge._outgoing.get_nowait())
    assert request['op'] == 'store.save_snippet'
    bridge.dispatch_message({'id': request['id'], 'ok': False, 'error': 'Database is read only'})
    assert page.note.text() == 'Database is read only'
    assert page.expansion.toPlainText() == 'Unsaved\ntext'
    assert page.trigger.text() == 'work signature'
