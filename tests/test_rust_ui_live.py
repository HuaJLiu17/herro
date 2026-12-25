"""Qt-to-native-core integration using isolated, input-disabled RPC mode.

These checks require a built native executable (HERRO_RUST_TEST_EXE overrides
the default target/debug/herro.exe). They never enable
desktop adapters, hooks, speech models, microphone capture or user profiles.
"""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import time

os.environ.setdefault('QT_QPA_PLATFORM', 'offscreen')

import pytest
from PySide6.QtCore import QTimer, Qt
from PySide6.QtGui import QFont, QFontDatabase
from PySide6.QtWidgets import QApplication, QStyleFactory, QLabel, QPushButton, QScrollArea

from herro.rust_bridge import RustBridge
from herro.ui_client import RustViewApp


ROOT = Path(__file__).resolve().parents[1]
EXE = Path(os.environ.get('HERRO_RUST_TEST_EXE', str(ROOT / 'target' / 'debug' / 'herro.exe')))


def until(qapp, predicate, *, timeout=10):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        qapp.processEvents()
        if predicate():
            return
        time.sleep(.005)
    raise AssertionError('Native Herro response did not arrive before the test deadline')


@pytest.fixture
def live_view(tmp_path, request):
    if not EXE.is_file():
        pytest.skip(f'Build {EXE} before native Qt integration checks')
    qapp = QApplication.instance() or QApplication([])
    if qapp.platformName() != 'offscreen':
        pytest.skip('Native Qt integration requires the offscreen platform')
    font = Path(os.environ.get('WINDIR', r'C:\Windows')) / 'Fonts' / 'segoeui.ttf'
    if font.is_file():
        QFontDatabase.addApplicationFont(str(font))
    from herro.theme import app_icon, palette, stylesheet
    qapp.setStyle(QStyleFactory.create('Fusion'))
    qapp.setStyleSheet(stylesheet(palette()))
    qapp.setWindowIcon(app_icon())
    profile = tmp_path / 'Isolated Rust Profile'
    profile.mkdir()
    # Begin with nondefault settings plus an opaque legacy value. This is the
    # synthetic equivalent of preserving an existing user's profile.
    (profile / 'settings.json').write_text(json.dumps({
        'hotkey': '6', 'speech_model': 'bark_pro', 'auto_paste': False,
        'learning_countdown': 5, 'writer_legacy_token': {'preserve': 'value'},
    }), encoding='utf-8')
    if getattr(request, 'param', None) == 'history300':
        with sqlite3.connect(profile / 'herro.db') as db:
            db.execute('CREATE TABLE history(id INTEGER PRIMARY KEY, created REAL, raw TEXT, '
                       'text TEXT, duration REAL, latency REAL, app TEXT, speech REAL)')
            db.executemany('INSERT INTO history VALUES(?,?,?,?,?,?,?,?)', [
                (index + 1, 1700000000 + index, f'Raw synthetic dictation {index}.',
                 f'Synthetic history entry {index}. ' + 'A longer fixture sentence. ' * 12,
                 8.0, .2, 'fixture', 5.0) for index in range(300)])
    env = dict(os.environ, HERRO_PROFILE=str(profile), HF_HUB_OFFLINE='1',
               HF_HUB_DISABLE_TELEMETRY='1')
    stderr = (tmp_path / 'native-core-stderr.txt').open('wb')
    child = subprocess.Popen([str(EXE), '--rpc', '--profile', str(profile),
                              '--project-root', str(ROOT)], cwd=ROOT, env=env,
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             stderr=stderr, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
    bridge = RustBridge(reader=child.stdout, writer=child.stdin)
    heartbeat_times = []
    original_notify = bridge.notify

    def measured_notify(operation, arguments=None):
        if operation == 'app.heartbeat':
            heartbeat_times.append((time.monotonic(), bool((arguments or {}).get('visible'))))
        return original_notify(operation, arguments)

    bridge.notify = measured_notify
    events = []
    bridge.event.connect(lambda name, data: events.append((name, data)))
    view = RustViewApp(qapp, bridge, profile, background=True)
    view._test_heartbeat_times = heartbeat_times
    until(qapp, lambda: view._ready or child.poll() is not None, timeout=30)
    assert child.poll() is None, 'Native core exited before the Qt view initialized'

    def call(operation, arguments=None):
        future = view.request(operation, arguments or {})
        until(qapp, future.done)
        return future.result()

    yield qapp, view, bridge, call, events, profile, child
    view.quitting = True
    view._heartbeat.stop()
    view.cancel_correction()
    if view._ready:
        view.hud.hide_now()
        view.tray.hide()
        view.window.close()
    if child.poll() is None:
        future = bridge.request('app.quit', {}, timeout=2)
        try:
            until(qapp, lambda: future.done() or child.poll() is not None, timeout=3)
        except AssertionError:
            pass
    try:
        child.wait(timeout=3)
    except subprocess.TimeoutExpired:
        child.kill()
        child.wait(timeout=3)
    bridge.close()
    for pipe in (child.stdin, child.stdout):
        if pipe:
            pipe.close()
    stderr.close()


def test_native_parent_bootstraps_all_pages_and_preserves_existing_settings(live_view):
    qapp, view, bridge, call, events, profile, child = live_view
    assert call('ping')['runtime'] == 'rust'
    assert view.settings.hotkey == '6'
    assert not view.settings.auto_paste
    for index in range(7):
        view.window.show_page(index)
        qapp.processEvents()
    future = view.update_settings(writing_style='verbatim', trailing_space=False)
    until(qapp, future.done)
    assert future.exception() is None
    until(qapp, lambda: view.settings.writing_style == 'verbatim')
    persisted = json.loads((profile / 'settings.json').read_text(encoding='utf-8'))
    assert persisted['hotkey'] == '6'
    assert persisted['writer_legacy_token'] == {'preserve': 'value'}
    assert persisted['writing_style'] == 'verbatim'
    assert persisted['trailing_space'] is False
    assert not list(profile.glob('*.wav'))


def test_native_mutations_refresh_qt_caches_and_tryit_uses_rust(live_view):
    qapp, view, bridge, call, events, profile, child = live_view
    view.window.show_page(1)
    future = view.store.upsert_word('Ferris', 'fair us')
    until(qapp, future.done)
    until(qapp, lambda: any(row.word == 'Ferris' for row in view.store.dictionary()))
    view.window.dictionary.test_in.setText('I met fair us today.')
    until(qapp, lambda: 'Ferris' in view.window.dictionary.test_out.text())
    view.window.show_page(4)
    page = view.window.snippets
    page.trigger.setText('rust signature')
    page.expansion.setPlainText('Ferris\nRust maintainer')
    page.save()
    until(qapp, lambda: page.note.text() == 'Snippet saved locally.')
    until(qapp, lambda: any(row.trigger == 'rust signature' for row in view.store.snippets()))
    assert next(row for row in view.store.snippets() if row.trigger == 'rust signature').text == 'Ferris\nRust maintainer'
    call('store.add_history', {'raw': 'I met fair us today.', 'text': 'I met Ferris today.',
                               'duration': 2.5, 'latency': .14, 'app': 'integration_test',
                               'speech': 1.75})
    view.store.invalidate()
    until(qapp, lambda: bool(view.store.history('Ferris')))
    row = view.store.history('Ferris')[0]
    assert row.raw == 'I met fair us today.' and row.corrected
    assert row.speech == 1.75
    view.review_text(row.raw, row.text, 'Native integration review', 'integration_test')
    assert view.window.scratchpad.source.toPlainText() == row.raw
    assert view.window.scratchpad.output.toPlainText() == row.text
    if screenshot_path := os.environ.get('HERRO_UI_SCREENSHOT'):
        qapp.processEvents()
        assert view.window.grab().save(screenshot_path)
    # QMainWindow.show() remains on the offscreen platform; no desktop app can
    # become the target of this test.
    with sqlite3.connect(profile / 'herro.db') as db:
        assert db.execute('select count(*) from history').fetchone()[0] == 1
        assert db.execute('select text from snippets where trigger=?', ('rust signature',)).fetchone()[0] == 'Ferris\nRust maintainer'


def test_native_correction_countdown_remains_rust_owned_and_saves_scope(live_view):
    qapp, view, bridge, call, events, profile, child = live_view
    call('learning.propose', {'old': 'fair us', 'new': 'Ferris', 'scope': 'integration_test'})
    until(qapp, lambda: view._correction_toast is not None)
    panel = view._correction_toast
    assert panel.remote and panel.remaining == pytest.approx(5, abs=.3)
    panel.hide()
    panel.tick()
    qapp.processEvents()
    assert call('store.learned_terms') == []
    panel.show_countdown()
    # A user action on the view sends a real native-core acceptance request.
    panel.accept()
    until(qapp, lambda: any(name == 'correction_closed' for name, _ in events))
    learned = call('store.learned_terms')
    assert len(learned) == 1
    assert learned[0][1:] == ['integration_test', 'Ferris', 'fair us']
    assert view._correction_toast is None


def test_native_countdown_expires_visibly_and_denial_prevents_learning(live_view):
    qapp, view, bridge, call, events, profile, child = live_view
    call('learning.propose', {'old': 'Ruber', 'new': 'Rupert', 'scope': 'chrome'})
    until(qapp, lambda: view._correction_toast is not None)
    assert view._correction_toast.isVisible()
    until(qapp, lambda: any(name == 'correction_closed' for name, _ in events), timeout=9)
    assert call('store.learned_terms')[0][1:] == ['chrome', 'Rupert', 'Ruber']
    call('learning.propose', {'old': 'cloud code', 'new': 'Claude Code', 'scope': 'claude'})
    until(qapp, lambda: view._correction_toast is not None)
    view._correction_toast.deny()
    until(qapp, lambda: view._correction_toast is None)
    assert len(call('store.learned_terms')) == 1
    call('learning.propose', {'old': 'cloud code', 'new': 'Claude Code', 'scope': 'claude'})
    assert view._correction_toast is None


def test_native_requests_leave_qt_loop_responsive_and_disconnect_is_terminal(live_view):
    qapp, view, bridge, call, events, profile, child = live_view
    ticks = []
    timer = QTimer(interval=1)
    timer.timeout.connect(lambda: ticks.append(time.monotonic()))
    timer.start()
    started = time.perf_counter()
    requests = [view.request('text.clean', {'text': 'um, I met fair us today.',
                                           'entries': [], 'remove_fillers': True}) for _ in range(40)]
    queued_seconds = time.perf_counter() - started
    until(qapp, lambda: all(item.done() for item in requests))
    timer.stop()
    assert queued_seconds < 1.0
    assert ticks, 'Qt timer did not run while native requests were outstanding'
    assert all(item.exception() is None for item in requests)
    child.terminate()
    child.wait(timeout=3)
    until(qapp, lambda: view.quitting and not bridge._alive)
    assert not bridge._alive
    assert isinstance(view.request('settings.get').exception(), ConnectionError)


@pytest.mark.parametrize('live_view', ['history300'], indirect=True)
def test_large_background_history_batches_preserve_all_cards_actions_and_heartbeat(live_view):
    qapp, view, bridge, call, events, profile, child = live_view
    home = view.window.home

    def cards():
        return [home.list_layout.itemAt(index).widget()
                for index in range(home.list_layout.count())
                if home.list_layout.itemAt(index).widget().objectName() == 'Card']

    until(qapp, lambda: len(view.store.history()) == 300)
    assert not view.window.isVisible()  # --background equivalent
    # Hidden startup keeps all history data but does not allocate its300cards.
    assert cards() == []
    hidden_epoch = home._history_render_epoch
    until(qapp, lambda: len(view._test_heartbeat_times) >= 3)
    assert all(not visible for _, visible in view._test_heartbeat_times)
    times = [stamp for stamp, _ in view._test_heartbeat_times]
    assert max(right - left for left, right in zip(times, times[1:])) < 2.5
    assert not call('app.diagnostics')['paused']
    added = call('store.add_history', {'raw': 'Updated synthetic entry.', 'text': 'Updated synthetic entry.',
                                      'duration': 1.0, 'latency': .1, 'app': 'fixture', 'speech': .8})
    view.store.invalidate()
    until(qapp, lambda: view.store.history()[0].text == 'Updated synthetic entry.')
    assert cards() == [] and home._history_render_epoch == hidden_epoch
    assert view.store.stats()['sessions'] == 301
    render_ticks = []
    render_timer = QTimer(interval=10)
    render_timer.timeout.connect(lambda: render_ticks.append((
        getattr(home, '_history_build_index', 0), getattr(home, '_history_render_index', 0))))
    render_timer.start()
    view.show_window()
    until(qapp, lambda: len(cards()) == 300, timeout=30)
    render_timer.stop()
    assert any(0 < built < 300 and published == 0 for built, published in render_ticks)
    assert [row.findChild(QLabel, 'Body').text() for row in cards()] == [
        row['text'] for row in call('store.history', {'limit': 300})]

    # Replacing a populated snapshot keeps its cards visible while the new
    # rows are staged. A second update cancels that incomplete snapshot, even
    # if it restores the data shown before staging started.
    original_rows = call('store.history', {'limit': 300})
    first_published = cards()[0]
    scroll = home.findChild(QScrollArea).verticalScrollBar()
    scroll.setValue(scroll.maximum() // 2)
    original_scroll = scroll.value()
    changed_rows = [dict(row) for row in original_rows]
    changed_rows[0]['text'] = changed_rows[0]['text'].replace('Updated', 'Staging')
    view.store._cache[('history', '')] = changed_rows
    home._refresh_list()
    cancelled_epoch = home._history_render_epoch
    home._render_history_batch(cancelled_epoch)
    assert 0 < home._history_build_index < len(changed_rows)
    assert cards()[0] is first_published and len(cards()) == 300
    view.store._cache[('history', '')] = original_rows
    home._refresh_list()
    home._render_history_batch(cancelled_epoch)  # an already queued callback
    assert home._history_build_index == 0
    until(qapp, lambda: home._history_render_index == 300 and cards()[0] is not first_published)
    assert [row.findChild(QLabel, 'Body').text() for row in cards()] == [row['text'] for row in original_rows]
    assert scroll.value() == original_scroll
    assert all(row.findChild(QLabel, 'Body').textInteractionFlags() & Qt.TextInteractionFlag.TextSelectableByMouse
               for row in cards())

    # Search during a partial batch must publish only the final query, with
    # its original grouping and native ordering.
    query = 'Synthetic history entry 29'
    query_rows = call('store.history', {'query': query})
    view.store._cache[('history', '')] = changed_rows
    home._refresh_list()
    home._render_history_batch(home._history_render_epoch)
    view.store._cache[('history', query)] = query_rows
    home.search.setText(query)
    home._search_timer.stop()
    home._refresh_list()
    until(qapp, lambda: home._history_render_index == len(query_rows))
    assert [row.findChild(QLabel, 'Body').text() for row in cards()] == [row['text'] for row in query_rows]
    from herro.ui import day_name
    assert [home.list_layout.itemAt(index).widget().text()
            for index in range(home.list_layout.count())
            if home.list_layout.itemAt(index).widget().objectName() == 'DayHeader'] == list(
                dict.fromkeys(day_name(row['created']) for row in query_rows))
    view.store._cache[('history', '')] = original_rows
    home.search.clear()
    home._search_timer.stop()
    home._refresh_list()
    until(qapp, lambda: home._history_render_index == 300)
    epoch = home._history_render_epoch
    first = cards()[0]
    # Unrelated view caches must not rebuild an identical history snapshot.
    view.store.seed({'dictionary': []})
    view.refresh_views()
    qapp.processEvents()
    assert home._history_render_epoch == epoch and cards()[0] is first
    buttons = {button.text(): button for button in first.findChildren(QPushButton)}
    buttons['Copy'].click()
    assert qapp.clipboard().text() == first.findChild(QLabel, 'Body').text()
    buttons['Review'].click()
    assert view.window.scratchpad.output.toPlainText() == first.findChild(QLabel, 'Body').text()
    view.window.show_page(0)
    buttons['Delete'].click()
    until(qapp, lambda: call('store.history', {'limit': 300})[0]['text'] != 'Updated synthetic entry.')
    until(qapp, lambda: len(cards()) == 300 and cards()[0].findChild(QLabel, 'Body').text() != 'Updated synthetic entry.')
    assert call('store.stats')['sessions'] == 300
    assert not call('app.diagnostics')['paused']


def test_lazy_pages_keep_all_routes_and_retain_scratchpad_edits(live_view):
    qapp, view, bridge, call, events, profile, child = live_view
    window = view.window
    assert set(window._pages) == {0}
    assert window.stack.count() == 7
    view.show_window()
    assert set(window._pages) == {0}
    names = ('home', 'dictionary', 'settings', 'writing', 'snippets', 'scratchpad', 'accuracy')
    for index, name in enumerate(names):
        window.show_page(index)
        page = getattr(window, name)
        assert window.stack.currentIndex() == index
        assert window.stack.currentWidget() is page
        assert window.stack.count() == 7
        assert set(window._pages) == set(range(index + 1))
    scratchpad = window.scratchpad
    scratchpad.present('Original local draft.', 'Preserved local edits.')
    window.show_page(0)
    window.show_page(5)
    assert window.scratchpad is scratchpad
    assert scratchpad.source.toPlainText() == 'Original local draft.'
    assert scratchpad.output.toPlainText() == 'Preserved local edits.'


def test_appearance_toggle_persists_and_keeps_other_settings_and_edits(live_view, tmp_path):
    from herro import theme
    qapp, view, bridge, call, events, profile, child = live_view
    original = call('settings.get')
    view.review_text('Original draft.', 'Keep these edits.')
    window = view.window
    window.theme_toggle.click()
    until(qapp, lambda: view.settings.appearance == 'dark' and window.theme_toggle.isEnabled())
    assert theme.palette() is theme.DARK
    assert window.theme_toggle.accessibleName() == 'Switch to light mode'
    assert window.stack.currentIndex() == 5
    assert window.scratchpad.output.toPlainText() == 'Keep these edits.'
    window.show_page(2)
    window.settings.appearance.setCurrentIndex(window.settings.appearance.findData('light'))
    until(qapp, lambda: view.settings.appearance == 'light')
    assert theme.palette() is theme.LIGHT
    theme.apply_appearance()  # Same callback used when Windows appearance changes.
    assert theme.palette() is theme.LIGHT
    changed = call('settings.get')
    assert {k: v for k, v in changed.items() if k != 'appearance'} == original
    saved = json.loads((profile / 'settings.json').read_text(encoding='utf-8'))
    assert saved['appearance'] == 'light'
    fresh = tmp_path / 'fresh-appearance-profile'
    fresh.mkdir()
    (fresh / 'settings.json').write_text(json.dumps(saved), encoding='utf-8')
    messages = '\n'.join(json.dumps(row) for row in (
        {'id': 1, 'op': 'settings.get'}, {'id': 2, 'op': 'app.quit'})) + '\n'
    result = subprocess.run([str(EXE), '--rpc', '--profile', str(fresh), '--project-root', str(ROOT)],
                            input=messages, text=True, capture_output=True, timeout=15,
                            creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
    assert result.returncode == 0, result.stderr
    response = next(json.loads(line) for line in result.stdout.splitlines() if json.loads(line).get('id') == 1)
    assert response['result']['appearance'] == 'light'
    call('settings.update', {'appearance': 'system'})
    assert view.settings.appearance == 'system'


def test_history_wrap_measurements_follow_native_width_font_theme_and_scale_changes(live_view, monkeypatch):
    from herro.ui import _HistoryBody
    text = 'Selectable history text with wrapping, punctuation and words. ' * 30
    cached, native = _HistoryBody(text), QLabel(text)
    native.setObjectName('Body')
    native.setWordWrap(True)
    for widget in (cached, native):
        widget.ensurePolished()

    def same_heights():
        for width in (180, 420, 720, 180):
            assert cached.heightForWidth(width) == native.heightForWidth(width)

    same_heights()
    font = QFont(cached.font())
    font.setPointSizeF(font.pointSizeF() + 3)
    for widget in (cached, native):
        widget.setFont(font)
    same_heights()
    for widget in (cached, native):
        widget.setStyleSheet('QLabel { font-size: 17pt; padding: 7px; }')
        widget.ensurePolished()
    same_heights()
    for widget in (cached, native):
        widget.setLayoutDirection(Qt.LayoutDirection.RightToLeft)
    same_heights()
    # Native Qt's monitor metrics cannot be changed without moving a desktop
    # window. Stub their cache-key reads to prove scale changes cannot reuse a
    # measurement made for the previous monitor, even without a font event.
    cached._height_cache.clear()
    assert cached.heightForWidth(420) == native.heightForWidth(420)
    first_key = next(iter(cached._height_cache))
    monkeypatch.setattr(cached, 'logicalDpiY', lambda: first_key[1] + 24)
    monkeypatch.setattr(cached, 'devicePixelRatioF', lambda: first_key[2] + .5)
    assert cached.heightForWidth(420) == native.heightForWidth(420)
    assert len(cached._height_cache) == 2 and first_key in cached._height_cache
    for width in range(200, 1400, 50):
        assert cached.heightForWidth(width) == native.heightForWidth(width)
    assert len(cached._height_cache) <= 8
    cached.deleteLater()
    native.deleteLater()


def test_rust_view_imports_do_not_load_capture_or_inference_stacks(tmp_path):
    environment = dict(os.environ, HERRO_PROFILE=str(tmp_path / 'import-profile'), HERRO_RUST_UI='1')
    script = ('import json,sys; import herro.ui,herro.ui_client,herro.writing_ui,herro.accuracy_ui,herro.hotkey; '
              'print(json.dumps([name for name in ("numpy","sounddevice","pynput","torch","transformers","onnx_asr") '
              'if name in sys.modules]))')
    completed = subprocess.run([sys.executable, '-B', '-c', script], cwd=ROOT, env=environment,
                               capture_output=True, text=True, timeout=15,
                               creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
    assert completed.returncode == 0, completed.stderr
    assert json.loads(completed.stdout) == []


def test_reopening_hidden_writing_reconciles_learned_terms_without_resetting_edits(live_view):
    qapp, view, bridge, call, events, profile, child = live_view
    view.window.show_page(3)
    page = view.window.writing
    page.context.setChecked(False)
    page.style.setCurrentIndex(page.style.findData('verbatim'))
    view.window.hide()
    call('store.remember_correction', {'scope': 'fixture', 'old': 'fair us', 'new': 'Ferris'})
    view.store.invalidate()
    assert not view.window.isVisible()
    view.show_window()
    until(qapp, lambda: any('fair us' in item.text() for item in page.learned.parentWidget().findChildren(QLabel)
                            if item.text().startswith('fixture:')))
    assert not page.context.isChecked()
    assert page.style.currentData() == 'verbatim'
    assert call('settings.get')['writing_style'] == 'natural'
