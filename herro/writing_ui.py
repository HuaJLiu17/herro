"""Local cleanup preferences, snippets and a manual review scratchpad."""
from __future__ import annotations

import difflib
import sqlite3

from PySide6.QtCore import Qt, QTimer
from PySide6.QtGui import QGuiApplication
from PySide6.QtWidgets import (
    QComboBox, QDialog, QFormLayout, QHBoxLayout, QInputDialog, QLineEdit,
    QMessageBox, QPlainTextEdit, QSplitter, QTextBrowser, QVBoxLayout, QWidget, QSpinBox, QDoubleSpinBox,
)

from .ui import ShortcutRecorder, _WrappingCheckBox, button, card, clear_layout, label, scroll_page
from .writing import STYLES
from .theme import palette

STYLE_NAMES = {"natural": "Standard cleanup", "verbatim": "Verbatim"}


def text_area(placeholder, height=100):
    area = QPlainTextEdit()
    area.setPlaceholderText(placeholder)
    area.setMinimumHeight(height)
    area.setMaximumHeight(height + 40)
    return area


class WritingPage(QWidget):
    def __init__(self, app):
        super().__init__()
        self.app = app
        self.setObjectName("Page")
        outer = QVBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)
        body = QWidget()
        lay = QVBoxLayout(body)
        lay.setContentsMargins(32, 28, 32, 28)
        lay.addWidget(label("Writing", "H1"))
        lay.addWidget(label("Standard cleanup, snippets and correction learning stay on this PC.", "Muted", True))
        self.status = label("", "Muted", True)
        lay.addWidget(self.status)
        c = card()
        form = QFormLayout(c)
        form.setContentsMargins(18, 16, 18, 16)
        self.context = _WrappingCheckBox("Read the active field for correction learning and app/site vocabulary")
        self.paste = _WrappingCheckBox("Paste dictation automatically\nOtherwise review it in Scratchpad")
        form.addRow(self.context)
        form.addRow(self.paste)
        self.style = QComboBox()
        for key in STYLES:
            self.style.addItem(STYLE_NAMES[key], key)
        form.addRow("Cleanup mode", self.style)
        self.richer = _WrappingCheckBox('Use active-window labels and website cues for richer context')
        self.learn = _WrappingCheckBox('Learn corrections with an auto-accept countdown and Deny button')
        self.countdown = QSpinBox()
        self.countdown.setRange(5, 60)
        self.countdown.setSuffix(' seconds')
        for widget in (self.richer, self.learn):
            form.addRow(widget)
        form.addRow('Correction countdown', self.countdown)
        form.addRow(button("Save writing preferences", slot=self.save))
        lay.addWidget(c)
        lay.addWidget(label("Cleanup modes for different apps", "H2"))
        lay.addWidget(label("Use outlook, chrome|gmail, site:gmail, or category:email / work_chat / personal_chat / document.", "Muted", True))
        row = QHBoxLayout()
        self.profile_app = QLineEdit(placeholderText="App or app|window text")
        self.profile_style = QComboBox()
        for key in STYLES:
            self.profile_style.addItem(STYLE_NAMES[key], key)
        row.addWidget(self.profile_app, 1)
        row.addWidget(self.profile_style)
        row.addWidget(button("Save app mode", slot=self.save_profile))
        lay.addLayout(row)
        self.profiles = QVBoxLayout()
        lay.addLayout(self.profiles)
        lay.addWidget(label('Restore original shortcut', 'H2'))
        self.bindings = QVBoxLayout()
        lay.addLayout(self.bindings)
        lay.addWidget(label('Learned terms for this app or website', 'H2'))
        self.learned = QVBoxLayout()
        lay.addLayout(self.learned)
        lay.addStretch()
        outer.addWidget(scroll_page(body))

    def refresh(self):
        settings = self.app.settings
        self.context.setChecked(settings.ai_context)
        self.paste.setChecked(settings.auto_paste)
        self.richer.setChecked(settings.richer_context)
        self.learn.setChecked(settings.learn_corrections)
        self.countdown.setValue(int(settings.learning_countdown))
        self.style.setCurrentIndex(self.style.findData(settings.writing_style))
        self.status.setText(self.app.writer_status)
        clear_layout(self.profiles)
        for app, style in settings.app_styles.items():
            row = QHBoxLayout()
            row.addWidget(label(f"{app}  ·  {STYLE_NAMES[style]}"), 1)
            row.addWidget(button("Remove", "Ghost", lambda _=False, app=app: self.remove_profile(app)))
            self.profiles.addLayout(row)
        clear_layout(self.bindings)
        for action in settings.quick_shortcuts:
            row = QVBoxLayout()
            row.addWidget(label('Restore last original', 'H2'))
            recorder = ShortcutRecorder(self.app, getter=lambda action=action: self.app.settings.quick_shortcuts.get(action, ''),
                setter=lambda spec, action=action: self.save_binding(action, spec))
            recorder.refresh()
            row.addWidget(recorder)
            row.addWidget(button('Disable shortcut', 'Ghost', lambda _=False, action=action: self.disable_binding(action)))
            self.bindings.addLayout(row)
        self.refresh_learned()

    def refresh_learned(self):
        """Refresh saved vocabulary without replacing unsaved preference edits."""
        clear_layout(self.learned)
        for term_id, scope, word, alias in self.app.store.learned_terms():
            row = QHBoxLayout()
            text = label(f'{scope}: {alias} → {word}', wrap=True)
            text.setTextFormat(Qt.TextFormat.PlainText)
            row.addWidget(text, 1)
            row.addWidget(button('Forget', 'Ghost', lambda _=False, term_id=term_id: self.forget(term_id)))
            self.learned.addLayout(row)

    def save(self):
        future = self.app.update_settings(ai_editing=False, preload_rewriter=False, command_hotkey="",
            ai_context=self.context.isChecked(), auto_paste=self.paste.isChecked(),
            writing_style=self.style.currentData(), richer_context=self.richer.isChecked(),
            learn_corrections=self.learn.isChecked(), learning_countdown=self.countdown.value())
        if getattr(self.app, 'rust_mode', False):
            self.status.setText('Saving writing preferences…')

            def complete(result):
                self.status.setText(str(result.exception()) if result.exception()
                                    else 'Preferences saved. ' + self.app.writer_status)
            future.add_done_callback(complete)
            return
        self.status.setText("Preferences saved. " + self.app.writer_status)

    def save_profile(self):
        app = self.profile_app.text().strip().casefold()
        if not app:
            return
        profiles = dict(self.app.settings.app_styles)
        profiles[app] = self.profile_style.currentData()
        self.app.update_settings(app_styles=profiles)
        self.refresh()

    def save_binding(self, action, spec):
        bindings = dict(self.app.settings.quick_shortcuts)
        bindings[action] = spec
        self.app.update_settings(quick_shortcuts=bindings)


    def disable_binding(self, action):
        self.save_binding(action, '')
        self.refresh()

    def forget(self, term_id):
        self.app.store.forget_term(term_id)
        self.refresh()

    def remove_profile(self, app):
        profiles = dict(self.app.settings.app_styles)
        profiles.pop(app, None)
        self.app.update_settings(app_styles=profiles)
        self.refresh()


class SnippetsPage(QWidget):
    def __init__(self, app):
        super().__init__()
        self.app = app
        self.edit_id = None
        self.setObjectName("Page")
        outer = QVBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)
        body = QWidget()
        lay = QVBoxLayout(body)
        lay.setContentsMargins(32, 28, 32, 28)
        lay.addWidget(label("Snippets", "H1"))
        lay.addWidget(label("Speak a distinctive trigger to insert an address, signature or other saved text. "
                            "Expansions keep their exact wording and line breaks.", "Muted", True))
        self.trigger = QLineEdit(placeholderText="Trigger, such as my work signature")
        self.expansion = text_area("Text to insert", 120)
        lay.addWidget(self.trigger)
        lay.addWidget(self.expansion)
        row = QHBoxLayout()
        row.addWidget(button("Save snippet", slot=self.save))
        row.addWidget(button("New", "Ghost", self.reset))
        row.addStretch()
        lay.addLayout(row)
        self.note = label("", "Muted", True)
        lay.addWidget(self.note)
        self.rows = QVBoxLayout()
        lay.addLayout(self.rows)
        lay.addStretch()
        outer.addWidget(scroll_page(body))

    def refresh(self):
        clear_layout(self.rows)
        for snippet in self.app.store.snippets():
            c = card()
            box = QVBoxLayout(c)
            row = QHBoxLayout()
            row.addWidget(label(snippet.trigger, "H2"), 1)
            row.addWidget(button("Edit", "Ghost", lambda _=False, s=snippet: self.edit(s)))
            row.addWidget(button("Delete", "Ghost", lambda _=False, s=snippet: self.delete(s)))
            box.addLayout(row)
            box.addWidget(label(snippet.text, "Muted", True))
            self.rows.addWidget(c)

    def reset(self):
        self.edit_id = None
        self.trigger.clear()
        self.expansion.clear()

    def edit(self, snippet):
        self.edit_id = snippet.id
        self.trigger.setText(snippet.trigger)
        self.expansion.setPlainText(snippet.text)

    def save(self):
        if getattr(self.app, 'rust_mode', False):
            future = self.app.store.save_snippet(self.trigger.text(), self.expansion.toPlainText(), self.edit_id)
            self.note.setText('Saving snippet…')

            def complete(result):
                if result.exception():
                    self.note.setText(str(result.exception()))
                    return
                self.note.setText('Snippet saved locally.')
                self.reset()
                self.refresh()
            future.add_done_callback(complete)
            return
        try:
            self.app.store.save_snippet(self.trigger.text(), self.expansion.toPlainText(), self.edit_id)
        except (ValueError, sqlite3.IntegrityError) as exc:
            self.note.setText(str(exc) if isinstance(exc, ValueError) else "That trigger already exists.")
            return
        self.note.setText("Snippet saved locally.")
        self.reset()
        self.refresh()

    def delete(self, snippet):
        if QMessageBox.question(self, "Delete snippet", f'Delete "{snippet.trigger}"?') == QMessageBox.StandardButton.Yes:
            self.app.store.delete_snippet(snippet.id)
            self.refresh()


class ScratchpadPage(QWidget):
    def __init__(self, app):
        super().__init__()
        self.app = app
        self._busy = False
        self._undo = []
        self._learn_baseline = ''
        self.learning_scope = 'global'
        self.setObjectName("Page")
        lay = QVBoxLayout(self)
        lay.setContentsMargins(26, 24, 26, 24)
        lay.addWidget(label("Scratchpad", "H1"))
        lay.addWidget(label("Review and manually edit dictation locally. The original stays available.", "Muted", True))
        row = QHBoxLayout()
        row.addWidget(button("From clipboard", "Ghost", self.from_clipboard))
        row.addStretch()
        lay.addLayout(row)
        self.source = QPlainTextEdit(placeholderText="Original text")
        self.source.setAccessibleName("Original text")
        self.output = QPlainTextEdit(placeholderText="Edited text appears here")
        self.output.setAccessibleName("Edited text")
        self._learn_timer = QTimer(self)
        self._learn_timer.setSingleShot(True)
        self._learn_timer.timeout.connect(self.offer_correction)
        self.output.textChanged.connect(lambda: self._learn_timer.start(1200))
        split = QSplitter(Qt.Orientation.Vertical)
        split.addWidget(self.source)
        split.addWidget(self.output)
        lay.addWidget(split, 1)
        row = QHBoxLayout()
        row.addWidget(button("Copy result", slot=self.copy))
        row.addWidget(button("Use as original", "Ghost", self.use_result))
        row.addWidget(button("Undo", "Ghost", self.undo))
        row.addWidget(button("View changes", "Ghost", self.diff))
        lay.addLayout(row)
        row = QHBoxLayout()
        row.addWidget(button("Remember correction", "Ghost", self.learn))
        row.addStretch()
        lay.addLayout(row)
        self.status = label("All processing stays on this PC.", "Muted", True)
        lay.addWidget(self.status)
        self.refresh()

    def refresh(self):
        pass

    def present(self, source, output="", message="", scope='global'):
        self.learning_scope = scope
        self._undo.append((self.source.toPlainText(), self.output.toPlainText()))
        self.source.setPlainText(source)
        self.output.setPlainText(output)
        self._learn_baseline = output
        self.status.setText(message or "Original and edited text are available for review.")

    def from_clipboard(self):
        text = QGuiApplication.clipboard().text()[:12000]
        self.present(text, text)


    def finish(self, source, result="", error="", seconds=0, warning=""):
        self._busy = False
        if error:
            self.status.setText(error)
            return
        if source != self.source.toPlainText():
            self.status.setText("The original changed; the result was discarded.")
            return
        self._undo.append((self.source.toPlainText(), self.output.toPlainText()))
        self.output.setPlainText(result)
        self._learn_baseline = result
        self.status.setText(warning or "Updated text is available for review.")

    def offer_correction(self):
        current = self.output.toPlainText()
        if getattr(self.app, 'rust_mode', False):
            self.app.scratchpad_correction(self._learn_baseline, current, self.learning_scope)
            self._learn_baseline = current
            return
        from .learning import correction_pair
        pair = correction_pair(self._learn_baseline, current)
        if pair and hasattr(self.app, 'propose_correction'):
            self.app.propose_correction(*pair, scope=self.learning_scope)
        self._learn_baseline = current

    def copy(self):
        if self.output.toPlainText():
            QGuiApplication.clipboard().setText(self.output.toPlainText())
            self.status.setText("Result copied.")

    def use_result(self):
        self._undo.append((self.source.toPlainText(), self.output.toPlainText()))
        self.source.setPlainText(self.output.toPlainText())

    def undo(self):
        if self._undo:
            source, output = self._undo.pop()
            self.source.setPlainText(source)
            self.output.setPlainText(output)
            self._learn_baseline = output

    def diff(self):
        dialog = QDialog(self)
        dialog.setWindowTitle("Changes")
        dialog.resize(900, 550)
        lay = QVBoxLayout(dialog)
        lay.setContentsMargins(24, 24, 24, 24)
        view = QTextBrowser()
        view.setOpenExternalLinks(False)
        colors = palette()
        dark = colors['bg'].lower() == '#1a1a1a'
        added = '#173e35' if dark else '#e4f3ea'
        removed = '#4a233a' if dark else '#fbe5ee'
        changed = '#413147' if dark else '#f0d7ff'
        view.setHtml(f"<style>table {{color:{colors['ink']};font-family:Figtree;}} "
                     f".diff_add {{background-color:{added};}} "
                     f".diff_sub {{background-color:{removed};}} "
                     f".diff_chg {{background-color:{changed};}} "
                     f"td {{padding:6px;}} .diff_header {{background-color:{colors['side']};"
                     f"color:{colors['muted']};}}</style>" +
                     difflib.HtmlDiff(wrapcolumn=55).make_table(
            self.source.toPlainText().splitlines(), self.output.toPlainText().splitlines(),
            fromdesc="Original", todesc="Edited"))
        lay.addWidget(view)
        dialog.exec()

    def learn(self):
        wrong, ok = QInputDialog.getText(self, "Remember correction", "What was heard incorrectly?")
        if not ok or not wrong.strip():
            return
        correct, ok = QInputDialog.getText(self, "Remember correction", "Correct word or phrase:")
        if not ok or not correct.strip() or wrong.strip().casefold() == correct.strip().casefold():
            return
        if len(wrong) > 120 or len(correct) > 120:
            self.status.setText("Use a word or short phrase, up to 120 characters.")
            return
        aliases = next((e.sounds_like for e in self.app.store.dictionary()
                        if e.word.casefold() == correct.strip().casefold()), [])
        future = self.app.store.upsert_word(correct, ", ".join(dict.fromkeys([*aliases, wrong.strip()])))
        if getattr(self.app, 'rust_mode', False):
            self.status.setText('Saving correction…')
            future.add_done_callback(lambda result: self.status.setText(
                str(result.exception()) if result.exception() else 'Correction added to your local dictionary.'))
            return
        self.status.setText("Correction added to your local dictionary.")

