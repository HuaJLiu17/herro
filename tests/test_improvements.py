import json
import threading
from concurrent.futures import Future
from pathlib import Path
from types import SimpleNamespace
import pytest
from herro.accuracy import error_rate
from herro.app_context import classify
from herro.config import Settings
from herro.fidelity import detail_problem
from herro.learning import correction_pair
from herro.store import Store
from herro.writing import WritingContext, safe_dictation, style_for


@pytest.mark.parametrize('source,candidate', [
    ('Check unit 12 and unit 14.', 'Check unit 12.'),
    ('Do not approve the estimate. The pump is running.', 'Approve the estimate. The pump is not running.'),
    ('Inspect the roof on Tuesday.', 'Inspect the roof on Thursday.'),
    ('The cost is $12.50.', 'The cost is $1250.'),
])
def test_edits_cannot_drop_numbers_move_negation_or_change_dates(source, candidate):
    assert not safe_dictation(source, candidate)


def test_explicit_self_correction_and_list_numbering_remain_allowed():
    assert safe_dictation('Set it to 5, actually 6.', 'Set it to 6.')
    assert safe_dictation('Book Tuesday, no, make that Thursday.', 'Book Thursday.')
    assert safe_dictation('Check the pump and call the vendor.', '1. Check the pump.\n2. Call the vendor.')




@pytest.mark.parametrize('before,after,pair', [
    ('Ask Ruber to inspect it.', 'Ask Rupert to inspect it.', ('Ruber', 'Rupert')),
    ('Ask cloud code to inspect it.', 'Ask Claude Code to inspect it.', ('cloud code', 'Claude Code')),
    ('The pump is running.', 'The pump is not running.', None),
    ('Approve it.', 'Do not approve it.', None),
    ('Go Tuesday.', 'Go Thursday.', None),
    ('The pump is working.', 'The pump was working.', None),
    ('Same text.', 'Same text!', None),
    ('', 'New text', None),
])
def test_learning_detects_small_replacements_only(before, after, pair):
    assert correction_pair(before, after) == pair


def test_scoped_learning_denial_and_forgetting_survive_restart(tmp_path):
    path = tmp_path / 'test.db'
    store = Store(path)
    original = store.dictionary()
    store.deny_correction('gmail', 'Ruber', 'Rupert')
    assert not store.remember_correction('gmail', 'Ruber', 'Rupert')
    assert store.remember_correction('slack', 'Ruber', 'Rupert')
    store.close()
    store = Store(path)
    try:
        assert store.dictionary() == original
        assert not any('Ruber' in e.sounds_like for e in store.dictionary_for('gmail'))
        assert any('Ruber' in e.sounds_like for e in store.dictionary_for('slack'))
        assert not store.remember_correction('slack', 'Ruber', 'Different')
        store.forget_term(store.learned_terms()[0][0])
        assert store.learned_terms() == []
    finally:
        store.close()


def test_correction_countdown_accepts_once_and_deny_cancels(monkeypatch):
    from PySide6.QtWidgets import QApplication
    from herro import learning_ui
    qapp = QApplication.instance() or QApplication([])
    clock = [0.]
    monkeypatch.setattr(learning_ui.time, 'monotonic', lambda: clock[0])
    events = []
    toast = learning_ui.CorrectionToast('Ruber', 'Rupert', 'gmail', 5,
        lambda: events.append('accept'), lambda: events.append('deny'))
    toast.show()
    qapp.processEvents()
    assert '5 seconds' in toast.countdown.text()
    for _ in range(10):
        clock[0] += .5
        toast.tick()
    toast.accept()
    assert events == ['accept']
    denied = learning_ui.CorrectionToast('Ruber', 'Rupert', 'gmail', 5,
        lambda: events.append('wrong'), lambda: events.append('deny'))
    denied.show()
    denied.deny()
    clock[0] += 20
    denied.tick()
    assert events == ['accept', 'deny']


def test_hidden_or_suspended_countdown_does_not_auto_accept(monkeypatch):
    from PySide6.QtWidgets import QApplication
    from herro import learning_ui
    qapp = QApplication.instance() or QApplication([])
    clock = [0.]
    monkeypatch.setattr(learning_ui.time, 'monotonic', lambda: clock[0])
    events = []
    toast = learning_ui.CorrectionToast('Ruber', 'Rupert', 'gmail', 5,
        lambda: events.append('saved'), lambda: None)
    clock[0] = 10
    toast.tick()
    assert toast.remaining == 5
    toast.show()
    qapp.processEvents()
    clock[0] = 30
    toast.tick()
    assert toast.remaining == 5 and not events
    toast.cancel()


def test_browser_classification_and_category_site_rules():
    assert classify('chrome', 'Budget', 'mail.google.com/mail/u/0') == ('gmail', 'email')
    assert classify('ms-teams') == ('', 'work_chat')
    settings = Settings(app_styles={'category:email': 'verbatim', 'site:gmail': 'natural'})
    assert style_for(settings, 'chrome', 'Gmail') == 'natural'
    assert style_for(settings, 'outlook') == 'verbatim'
    assert style_for(settings, 'chrome', 'Budget', 'gmail', 'email') == 'natural'


def test_visible_address_takes_precedence_over_website_words_in_title():
    assert classify('chrome', 'Gmail advice', 'example.com/mail.google.com') == ('', 'other')
    assert classify('chrome', 'Budget', 'mail.google.com/mail/u/0') == ('gmail', 'email')
    assert classify('chrome', 'Gmail', 'notgmail.example') == ('', 'other')


def test_context_name_exception_permits_only_one_plausible_reference_name():
    from herro.fidelity import contextual_name_only
    assert contextual_name_only('Tell Jeff to review it.', 'Tell Jev to review it.', 'Jev reviews the video.')
    assert not contextual_name_only('Tell Jeff to review it.', 'Tell Jev to approve it.', 'Jev reviews the video.')
    assert not contextual_name_only('Pay Jeff.', 'Say Jeff.', 'Say Jeff.')


def test_accuracy_score_counts_omissions_and_substitutions():
    assert error_rate('Check unit twelve and unit fourteen.', 'Check unit twelve.') == .5
    assert error_rate('Hello, Herro!', 'hello herro') == 0
    assert error_rate('The fan is running', 'The fan is stopped') == .25




def test_turning_off_learning_cancels_pending_timer_without_saving():
    from herro.app import HerroApp
    proposals = []
    fake = SimpleNamespace(quitting=False, settings=Settings(learn_corrections=False),
        store=SimpleNamespace(correction_allowed=lambda *args: pytest.fail('learning disabled')))
    HerroApp.propose_correction(fake, 'Ruber', 'Rupert', 'gmail')


def test_watcher_ignores_other_fields_and_only_offers_own_text_correction():
    from herro.app import HerroApp
    import time
    snapshot = WritingContext(before='Ask Ruber.', app='chrome', site='gmail', hwnd=9, focus_id=(1,))
    future = Future()
    future.set_result(WritingContext(before='Ask Rupert.', hwnd=9, focus_id=(1,)))
    offered = []
    watch = {'context': snapshot, 'text': 'Ask Ruber.', 'prefix': '', 'suffix': '', 'started': time.monotonic()}
    fake = SimpleNamespace(_watch=watch, quitting=False, _watch_future=future,
        propose_correction=lambda *args, **kwargs: offered.append((args, kwargs)))
    HerroApp.watch_correction(fake)
    watch['changed_at'] -= 2
    fake._watch_future = future
    HerroApp.watch_correction(fake)
    assert offered == [(('Ruber', 'Rupert'), {'scope': 'gmail'})]
    future = Future()
    future.set_result(WritingContext(before='Ask Someone.', hwnd=10, focus_id=(2,)))
    fake._watch, fake._watch_future = watch, future
    HerroApp.watch_correction(fake)
    assert len(offered) == 1 and fake._watch is None
