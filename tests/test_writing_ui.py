import os
os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")

from concurrent.futures import Future
from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace

import pytest
from PySide6.QtWidgets import QApplication
from PySide6.QtGui import QFontDatabase

from herro.config import Settings
from herro.hotkey import Hotkey
from herro.store import Store
from herro.ui import MainWindow


@pytest.fixture
def window(tmp_path, monkeypatch):
    qapp = QApplication.instance() or QApplication([])
    font = Path(os.environ.get("WINDIR", r"C:\Windows")) / "Fonts" / "segoeui.ttf"
    if font.is_file():
        QFontDatabase.addApplicationFont(str(font))
    store = Store(tmp_path / "data.db")
    from herro import accuracy_ui
    monkeypatch.setattr(accuracy_ui, 'APP_DIR', tmp_path)
    def ordinary(words):
        result = Future()
        result.set_result(set())
        return result
    app = SimpleNamespace(settings=Settings(), store=store, engine_status="Ready",
        writer_status="Standard local cleanup", command_hotkey=None, quitting=True,
        hotkey=SimpleNamespace(hotkey=Hotkey.parse("6")),
        targeter=SimpleNamespace(ordinary_words=ordinary), review_text=lambda *args: None,
        run_transform=lambda *args: None)
    app.update_settings = lambda **changes: setattr(app, "settings", replace(app.settings, **changes))
    ui = MainWindow(app)
    app.window = ui
    yield ui, app, qapp
    ui.close()
    store.close()


def test_new_pages_load_without_hooks_or_user_data_and_preferences_save(window):
    ui, app, qapp = window
    for page in (ui.writing, ui.snippets, ui.scratchpad):
        ui.show_page(ui.stack.indexOf(page))
        qapp.processEvents()
    ui.writing.context.setChecked(False)
    ui.writing.style.setCurrentIndex(ui.writing.style.findData("verbatim"))
    ui.writing.save()
    assert app.settings.ai_context is False and app.settings.writing_style == "verbatim"
    assert app.settings.hotkey == "163"


def test_snippet_ui_persists_multiline_content_and_scratchpad_keeps_original(window):
    ui, app, _ = window
    ui.snippets.trigger.setText("work signature")
    ui.snippets.expansion.setPlainText("Hua\nFacilities")
    ui.snippets.save()
    assert app.store.snippets()[0].text == "Hua\nFacilities"
    ui.scratchpad.present("Original.", "Edited.")
    ui.scratchpad.use_result()
    ui.scratchpad.undo()
    assert ui.scratchpad.source.toPlainText() == "Original."
    ui.scratchpad.finish("Different source", "Stale edit")
    assert ui.scratchpad.output.toPlainText() == "Edited."


def test_typed_language_is_saved_only_after_complete_input(window):
    ui, app, _ = window
    ui.show_page(2)
    ui.settings.speech_language.setEditText("it")
    ui.settings.commit()
    assert app.settings.speech_language == "it"


def test_accuracy_page_saves_only_explicit_samples_and_keeps_corrected_reference(window):
    import json
    import numpy as np
    ui, app, _ = window
    page = ui.accuracy
    assert not page.manifest.exists()
    page.pending = (np.ones(8000, dtype=np.float32) * .1, 16000)
    page.save_sample()
    assert not page.manifest.exists()  # intended text is required
    page.expected.setPlainText('Check unit 12 and unit 14.')
    page.save_sample()
    data = json.loads(page.manifest.read_text())
    assert len(data['cases']) == 1
    assert (page.folder / data['cases'][0]['audio']).is_file()
    page.samples.setCurrentRow(0)
    page.expected.setPlainText('Check unit 12 and unit 15.')
    page.update_case()
    assert json.loads(page.manifest.read_text())['cases'][0]['expected'] == 'Check unit 12 and unit 15.'
    assert app.store.history() == []


def test_removed_ai_controls_are_absent_but_manual_tools_remain(window):
    from PySide6.QtWidgets import QPushButton
    ui, app, _ = window
    # Inspect every page after its first navigation, including pages whose
    # presentation is now constructed only when opened.
    for index in range(ui.stack.count()):
        ui.show_page(index)
    texts = {button.text() for button in ui.findChildren(QPushButton)}
    assert 'Rewrite' not in texts and 'Save custom rewrite' not in texts
    assert 'Copy result' in texts and 'Remember correction' in texts
    assert not hasattr(ui.writing, 'preload') and not hasattr(ui.writing, 'ai')
    assert not app.settings.ai_editing and app.settings.command_hotkey == ''
