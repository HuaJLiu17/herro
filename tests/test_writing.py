import json
from concurrent.futures import Future
from types import SimpleNamespace

import pytest

from herro.config import Settings
from herro.store import DictEntry, Snippet, Store
from herro.writing import WritingContext, WritingEngine, mask_snippets, restore_snippets, safe_dictation, style_for




def test_dictionary_aliases_apply_without_a_writing_model():
    result = WritingEngine().process("Ask cloud code to review it.", Settings(),
        [DictEntry(1, "Claude Code", ["cloud code"])], context=WritingContext(app="editor"))
    assert result.text == "Ask Claude Code to review it."
    assert result.warning == "" and result.seconds == 0


def test_cleanup_never_starts_a_process_or_contacts_a_service(monkeypatch):
    import subprocess
    import urllib.request
    monkeypatch.setattr(subprocess, 'Popen', lambda *args, **kwargs: pytest.fail('no writing process'))
    monkeypatch.setattr(urllib.request, 'urlopen', lambda *args, **kwargs: pytest.fail('no service request'))
    result = WritingEngine().process("Um, a sentence.", Settings(ai_editing=True),
        context=WritingContext(before="private context", selected="private selection"))
    assert result.text == "A sentence." and result.warning == ""


def test_protected_fields_and_verbatim_do_not_call_writer_or_expand_snippets():
    engine = WritingEngine()
    assert engine.process("Um, my signature", Settings(), snippets=[Snippet(1, "my signature", "Private")],
                          context=WritingContext(protected=True)).text == "Um, my signature"
    assert engine.process("Um, um, words.", Settings(writing_style="verbatim")).text == "Um, um, words."


def test_standard_cleanup_expands_snippets_without_model_errors():
    result = WritingEngine().process("Um, use my signature", Settings(),
        snippets=[Snippet(1, "my signature", "Hua\nFacilities")])
    assert result.text == "Use Hua\nFacilities"
    assert result.warning == "" and result.seconds == 0


def test_snippets_are_whole_phrases_and_not_rewritten_by_ai():
    masked, replacements = mask_snippets("Use my signature and my signature today.",
                                         [Snippet(1, "my signature", "Hua\nA precise signature.")])
    assert len(replacements) == 2
    assert restore_snippets(masked, replacements).count("A precise signature.") == 2
    with pytest.raises(ValueError):
        restore_snippets("The writer dropped a token", replacements)
    assert mask_snippets("wordplay", [Snippet(1, "word", "X")])[0] == "wordplay"


@pytest.mark.parametrize("source", [
    "The cost is $1250.", "Do not approve it.",
    "Visit https://example.com/test", "Email a@example.com",
])
def test_standard_cleanup_preserves_details_and_literals(source):
    result = WritingEngine().process(source, Settings())
    assert result.warning == "" and result.text == source


def test_self_correction_may_drop_obsolete_number_and_list_may_add_item_numbers():
    assert safe_dictation("Set it to 5, actually 6.", "Set it to 6.")
    assert safe_dictation("Check the pump and call the vendor.", "1. Check the pump.\n2. Call the vendor.")


def test_app_styles_choose_specific_window_over_process_default():
    settings = Settings(app_styles={"chrome": "natural", "chrome|gmail": "verbatim"})
    assert style_for(settings, "Chrome", "Gmail - inbox") == "verbatim"
    assert style_for(settings, "Chrome", "Chat") == "natural"
    assert style_for(settings, "editor") == "natural"
    assert Settings().app_styles is not Settings().app_styles


def test_removed_model_migrates_to_bark_without_losing_current_shortcut(monkeypatch, tmp_path):
    from herro import config

    path = tmp_path / "settings.json"
    path.write_text(json.dumps({"hotkey": "6", "speech_model": "parakeet", "device": "gpu",
                                "app_styles": ["bad"], "ai_editing": "false", "ai_timeout": "bad"}))
    monkeypatch.setattr(config, "SETTINGS_PATH", path)
    settings = Settings.load()
    assert settings.hotkey == "6" and settings.speech_model == "bark_pro" and settings.device == "gpu"
    assert settings.app_styles == {} and settings.ai_editing is False and settings.ai_timeout == 18
    settings.command_hotkey = ""
    settings.save()
    assert Settings.load().command_hotkey == ""


def test_snippet_migration_and_crud_preserve_dictionary_and_history(tmp_path):
    store = Store(tmp_path / "data.db")
    try:
        store.add_history("heard", "written", 2, .2, "test", 1)
        dictionary = store.dictionary()
        store.save_snippet("my signature", "Hua\nTeam")
        snippet = store.snippets()[0]
        store.save_snippet("work signature", "Hua\nFacilities", snippet.id)
        assert store.snippets()[0].text == "Hua\nFacilities"
        assert store.dictionary() == dictionary and store.history()[0].text == "written"
        with pytest.raises(ValueError):
            store.save_snippet("", "text")
        store.delete_snippet(snippet.id)
        assert store.snippets() == []
    finally:
        store.close()


def test_legacy_ai_shortcuts_and_preload_are_disabled_on_migration(monkeypatch, tmp_path):
    from herro import config
    path = tmp_path / 'settings.json'
    path.write_text(json.dumps({'hotkey':'6','ai_editing':True,'preload_rewriter':True,
        'command_hotkey':'17+18+32','quick_shortcuts':{'polish':'17+18+80','restore':'17+18+8'}}))
    monkeypatch.setattr(config, 'SETTINGS_PATH', path)
    settings = config.Settings.load()
    assert not settings.ai_editing and not settings.preload_rewriter
    assert settings.command_hotkey == '' and settings.hotkey == '6'
    assert settings.quick_shortcuts == {'restore':'17+18+8'}


def test_changed_selection_or_window_cannot_be_overwritten(monkeypatch):
    from herro import target
    from herro.context import Surroundings

    resolver = object.__new__(target.Targeter)
    resolver._focused = lambda: (object(), (1, 2))
    resolver._read_context = lambda *args: Surroundings("Before", "After", "Selected")
    monkeypatch.setattr(target.user32, "GetForegroundWindow", lambda: 99)
    snapshot = WritingContext(before="Before", after="After", selected="Selected", hwnd=99, focus_id=(1, 2))
    assert resolver._selection_matches(snapshot)
    snapshot.selected = "Changed"
    assert not resolver._selection_matches(snapshot)
    snapshot.hwnd = 100
    assert not resolver._selection_matches(snapshot)


def test_dictation_worker_uses_local_edit_before_delivering_result(monkeypatch):
    import queue
    from herro import app

    monkeypatch.setattr(app.audio, "speech_seconds", lambda *args: 1)
    results = []
    jobs = queue.Queue()
    import numpy as np
    context = Future()
    context.set_result(WritingContext(app="editor"))
    jobs.put((np.ones(16000), 16000, 1, app.time.monotonic(), "editor", None, context,
              "dictation", Settings()))
    jobs.put(None)
    fake = SimpleNamespace(_jobs=jobs, engine=SimpleNamespace(transcribe=lambda *args: "Um, source."),
        writing=WritingEngine(),
        store=SimpleNamespace(dictionary=lambda: [], snippets=lambda: []),
        sig_result=SimpleNamespace(emit=results.append))
    app.HerroApp._worker(fake)
    assert results[0]["raw"] == "Um, source."
    assert results[0]["text"] == "Source."
    assert results[0]["latency"] >= 0


def test_whisper_selection_does_not_load_bark(monkeypatch):
    from herro.engine import Engine
    from herro.bark import BarkRecognizer
    from herro.whisper import WhisperRecognizer

    requested = []
    recognizer = SimpleNamespace(backend="Whisper Turbo / CPU int8 / es", recognize=lambda audio: "Hola.")
    monkeypatch.setattr(WhisperRecognizer, "load", lambda language: (requested.append(language) or recognizer))
    monkeypatch.setattr(BarkRecognizer, "load", lambda *args: pytest.fail("unneeded Bark load"))
    engine = Engine()
    assert engine.load("gpu", "whisper_turbo", "es") == recognizer.backend
    assert requested == ["es"] and engine.model_key == "whisper_turbo" and engine.ready.is_set()






def test_turning_off_auto_paste_also_stops_already_processing_dictation():
    from herro.app import HerroApp
    reviews = []
    fake = SimpleNamespace(quitting=False, settings=Settings(auto_paste=False),
        store=SimpleNamespace(add_history=lambda *args: None),
        hud=SimpleNamespace(hide_now=lambda: None),
        review_text=lambda *args: reviews.append(args),
        window=SimpleNamespace(isVisible=lambda: False),
        _paste_when_key_released=lambda *args: pytest.fail("automatic paste was disabled"))
    HerroApp.on_result(fake, {"raw": "Source.", "text": "Edited.", "settings": Settings(auto_paste=True),
        "seconds": 1, "latency": .2, "app": "editor", "target": None})
    assert reviews[0][:2] == ("Source.", "Edited.")
