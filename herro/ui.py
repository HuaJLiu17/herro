"""Main window: home (stats + history), dictionary, settings."""
from __future__ import annotations

import datetime as dt
import os
from typing import TYPE_CHECKING

from PySide6.QtCore import Qt, QTimer, Signal
from PySide6.QtGui import QGuiApplication
from PySide6.QtWidgets import (
    QButtonGroup, QCheckBox, QComboBox, QFormLayout, QFrame, QGridLayout, QHBoxLayout, QLabel, QLineEdit,
    QMainWindow, QMessageBox, QPushButton, QScrollArea, QStackedWidget, QVBoxLayout, QWidget,
)

from . import audio
from .cleanup import clean
from .config import APP_DIR, DEVICES
from .hotkey import Hotkey, key_name
from .store import TYPING_WPM
from .theme import icon_pixmap

if TYPE_CHECKING:
    from .app import HerroApp


def label(text: str, name: str = "", wrap: bool = False) -> QLabel:
    w = QLabel(text)
    if name:
        w.setObjectName(name)
    w.setWordWrap(wrap)
    return w


def button(text: str, name: str = "", slot=None) -> QPushButton:
    b = QPushButton(text)
    b.setCursor(Qt.CursorShape.PointingHandCursor)
    if name:
        b.setObjectName(name)
    if slot:
        b.clicked.connect(slot)
    return b


def card(name: str = "Card") -> QFrame:
    f = QFrame()
    f.setObjectName(name)
    return f


def clear_layout(layout) -> None:
    if layout is None:
        return
    while layout.count():
        item = layout.takeAt(0)
        if w := item.widget():
            w.setParent(None)  # disappear now, not at the next deferred-delete pass
            w.deleteLater()
        elif sub := item.layout():
            clear_layout(sub)


def scroll_page(content: QWidget) -> QScrollArea:
    area = QScrollArea()
    area.setWidgetResizable(True)
    area.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
    area.setWidget(content)
    return area


def day_name(ts: float) -> str:
    d = dt.date.fromtimestamp(ts)
    today = dt.date.today()
    if d == today:
        return "TODAY"
    if d == today - dt.timedelta(days=1):
        return "YESTERDAY"
    return d.strftime("%A, %B %d").upper()


class HomePage(QWidget):
    def __init__(self, app: "HerroApp"):
        super().__init__()
        self.app = app
        self.setObjectName("Page")
        outer = QVBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)
        body = QWidget()
        lay = QVBoxLayout(body)
        lay.setContentsMargins(32, 28, 32, 28)
        lay.setSpacing(14)

        lay.addWidget(label("Herro, let's get talking.", "H1"))

        hint = card("Hint")
        hl = QHBoxLayout(hint)
        hl.setContentsMargins(16, 12, 16, 12)
        self.hint_text = label("", wrap=True)
        self.hint_text.setTextFormat(Qt.TextFormat.RichText)
        hl.addWidget(self.hint_text, 1)
        lay.addWidget(hint)

        stats = QGridLayout()
        stats.setSpacing(10)
        self.stat_labels = {}
        for col, (key, title) in enumerate(
            [("words", "words dictated"), ("wpm", "average wpm"), ("sessions", "dictations"), ("saved_min", "minutes saved*")]
        ):
            c = card()
            cl = QVBoxLayout(c)
            cl.setContentsMargins(16, 12, 16, 12)
            cl.setSpacing(0)
            value = label("0", "StatValue")
            cl.addWidget(value)
            cl.addWidget(label(title, "StatLabel"))
            stats.addWidget(c, 0, col)
            self.stat_labels[key] = value
        lay.addLayout(stats)
        lay.addWidget(label(f"*compared with typing at {TYPING_WPM} words per minute", "Meta"))

        head = QHBoxLayout()
        head.addWidget(label("History", "H2"))
        head.addStretch()
        self.search = QLineEdit(placeholderText="Search history")
        self.search.setClearButtonEnabled(True)
        self.search.setFixedWidth(240)
        self._search_timer = QTimer(self, singleShot=True, interval=200, timeout=self.refresh)
        self.search.textChanged.connect(lambda _: self._search_timer.start())
        head.addWidget(self.search)
        lay.addSpacing(8)
        lay.addLayout(head)

        self.list_layout = QVBoxLayout()
        self.list_layout.setSpacing(8)
        lay.addLayout(self.list_layout)
        lay.addStretch()
        outer.addWidget(scroll_page(body))

    def refresh(self) -> None:
        s = self.app.settings
        key = Hotkey.parse(s.hotkey).label
        kbd = f"<span style='font-weight:600'>[ {key} ]</span>"
        self.hint_text.setText(
            f"Hold {kbd} anywhere and speak, then let go to paste. "
            f"Double-tap {kbd} for hands-free, then press it again to finish. <b>Esc</b> cancels."
        )
        for k, v in self.app.store.stats().items():
            self.stat_labels[k].setText(f"{v:,}")

        clear_layout(self.list_layout)
        items = self.app.store.history(self.search.text().strip())
        if not items:
            msg = "Nothing matches that search." if self.search.text() else "Your dictations will show up here."
            self.list_layout.addWidget(label(msg, "Muted"))
            return
        current_day = None
        for item in items:
            day = day_name(item.created)
            if day != current_day:
                self.list_layout.addWidget(label(day, "DayHeader"))
                current_day = day
            self.list_layout.addWidget(self._row(item))

    def _row(self, item) -> QFrame:
        c = card()
        v = QVBoxLayout(c)
        v.setContentsMargins(16, 10, 10, 12)
        v.setSpacing(4)
        top = QHBoxLayout()
        top.setSpacing(8)
        when = dt.datetime.fromtimestamp(item.created).strftime("%I:%M %p").lstrip("0")
        spoken = f"{item.speech:.1f}s speech" if item.speech is not None else f"{item.duration:.1f}s audio"
        meta = f"{when}  ·  {spoken}  ·  {item.latency:.2f}s to text"
        if item.app:
            meta += f"  ·  {item.app}"
        top.addWidget(label(meta, "Meta"))
        if item.corrected:
            chip = label("corrected", "Chip")
            chip.setToolTip(f"Heard: {item.raw}")
            top.addWidget(chip)
        top.addStretch()

        copy_btn = button("Copy", "Ghost")

        def do_copy():
            QGuiApplication.clipboard().setText(item.text)
            copy_btn.setText("Copied")
            QTimer.singleShot(1200, lambda: copy_btn.setText("Copy"))

        copy_btn.clicked.connect(do_copy)
        top.addWidget(copy_btn)
        top.addWidget(button("Delete", "Ghost", lambda: (self.app.store.delete_history(item.id), self.refresh())))
        v.addLayout(top)
        body = label(item.text, "Body", wrap=True)
        body.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
        v.addWidget(body)
        return c


class DictionaryPage(QWidget):
    _risky = Signal(object)  # spell-check thread -> UI thread

    def __init__(self, app: "HerroApp"):
        super().__init__()
        self.app = app
        self._alias_labels: dict[str, list] = {}
        self._risky.connect(self._mark_risky)
        self.setObjectName("Page")
        outer = QVBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)
        body = QWidget()
        lay = QVBoxLayout(body)
        lay.setContentsMargins(32, 28, 32, 28)
        lay.setSpacing(14)
        lay.addWidget(label("Dictionary", "H1"))
        lay.addWidget(label(
            "Teach Herro names and jargon. When the model hears one of the “sounds like” spellings, "
            "Herro swaps in your word. Capitalization of the word itself is enforced too. A ⚠ marks a "
            "spelling that is also an ordinary word, so it is replaced whenever you say it.",
            "Muted", wrap=True))

        form = card()
        fl = QGridLayout(form)
        fl.setContentsMargins(16, 14, 16, 14)
        fl.setHorizontalSpacing(10)
        self.word = QLineEdit(placeholderText="Word, e.g. Claude Code")
        self.aliases = QLineEdit(placeholderText="Sounds like, comma separated: cloud code, claw code")
        self.word.returnPressed.connect(self.save)
        self.aliases.returnPressed.connect(self.save)
        fl.addWidget(self.word, 0, 0)
        fl.addWidget(self.aliases, 0, 1)
        fl.addWidget(button("Save word", "Primary", self.save), 0, 2)
        fl.setColumnStretch(0, 2)
        fl.setColumnStretch(1, 3)
        lay.addWidget(form)

        tester = card()
        tl = QVBoxLayout(tester)
        tl.setContentsMargins(16, 12, 16, 12)
        tl.addWidget(label("Try it", "H2"))
        self.test_in = QLineEdit(placeholderText="Type a sentence as the model might hear it, e.g. “um, I love cloud code”")
        self.test_out = label("", "Muted", wrap=True)
        self.test_in.textChanged.connect(self.run_test)
        tl.addWidget(self.test_in)
        tl.addWidget(self.test_out)
        lay.addWidget(tester)

        lay.addSpacing(6)
        self.count = label("", "H2")
        lay.addWidget(self.count)
        self.list_layout = QVBoxLayout()
        self.list_layout.setSpacing(6)
        lay.addLayout(self.list_layout)
        lay.addStretch()
        outer.addWidget(scroll_page(body))

    def save(self) -> None:
        word = self.word.text().strip()
        if not word:
            self.word.setFocus()
            return
        self.app.store.upsert_word(word, self.aliases.text())
        self.word.clear()
        self.aliases.clear()
        self.word.setFocus()
        self.refresh()

    def run_test(self) -> None:
        text = self.test_in.text().strip()
        self.test_out.setText(
            f"→ {clean(text, self.app.store.dictionary(), self.app.settings.remove_fillers)}" if text else ""
        )

    def refresh(self) -> None:
        entries = self.app.store.dictionary()
        self.count.setText(f"{len(entries)} words")
        clear_layout(self.list_layout)
        self._alias_labels = {}
        for e in entries:
            c = card()
            h = QHBoxLayout(c)
            h.setContentsMargins(16, 8, 8, 8)
            w = label(e.word)
            w.setStyleSheet("font-weight: 600;")
            w.setMinimumWidth(160)
            h.addWidget(w)
            aliases = label(", ".join(e.sounds_like) or "—", "Muted", wrap=True)
            h.addWidget(aliases, 1)
            aliases.setProperty("plain", aliases.text())
            for alias in e.sounds_like:
                self._alias_labels.setdefault(alias.lower(), []).append((aliases, e.word))

            def edit(_=False, e=e):
                self.word.setText(e.word)
                self.aliases.setText(", ".join(e.sounds_like))
                self.aliases.setFocus()

            h.addWidget(button("Edit", "Ghost", edit))
            h.addWidget(button("Remove", "Ghost", lambda _=False, e=e: (self.app.store.delete_word(e.id), self.refresh())))
            self.list_layout.addWidget(c)
        self.run_test()
        self._check_aliases({a for e in entries for a in e.sounds_like})

    def _check_aliases(self, aliases: set) -> None:
        """Flag 'sounds like' spellings that are ordinary words: they fire on normal speech too."""
        if not aliases:
            return
        future = self.app.targeter.ordinary_words(tuple(aliases))
        future.add_done_callback(
            lambda f: None if f.exception() else self._risky.emit({a.lower() for a in (f.result() or ())})
        )

    def _mark_risky(self, risky: set) -> None:
        for alias in risky:
            for widget, word in self._alias_labels.get(alias, []):
                try:
                    widget.setText(str(widget.property("plain")) + "  ⚠")
                    widget.setToolTip(
                        f"“{alias}” is an ordinary word, so saying it in any sentence becomes “{word}”."
                    )
                except RuntimeError:  # the row was rebuilt while the check ran
                    pass


class KeyCaps(QWidget):
    def __init__(self):
        super().__init__()
        self._lay = QHBoxLayout(self)
        self._lay.setContentsMargins(0, 0, 0, 0)
        self._lay.setSpacing(6)

    def set_keys(self, names: list[str], placeholder: str = "") -> None:
        clear_layout(self._lay)
        for i, name in enumerate(names):
            if i:
                self._lay.addWidget(label("+", "Muted"))
            self._lay.addWidget(label(name, "Kbd"))
        if not names and placeholder:
            self._lay.addWidget(label(placeholder, "Muted"))
        self._lay.addStretch()


class ShortcutRecorder(QWidget):
    """Shows the dictation shortcut and records a new one from the keyboard."""

    _keys = Signal(object, bool)  # hook thread -> UI thread
    PRESETS = [
        ("Keys:", [("Right Ctrl", "163"), ("Right Alt", "165"), ("Ctrl + Win", "17+91"), ("Caps Lock", "20")]),
        ("Mouse:", [("Back button", "5"), ("Forward button", "6")]),
    ]

    def __init__(self, app: "HerroApp"):
        super().__init__()
        self.app = app
        self._keys.connect(self._on_keys)
        lay = QVBoxLayout(self)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(8)

        row = QHBoxLayout()
        row.setSpacing(8)
        self.caps = KeyCaps()
        row.addWidget(self.caps, 1)
        self.change = button("Change", slot=self.toggle)
        self.change.setMinimumWidth(90)
        row.addWidget(self.change)
        lay.addLayout(row)

        picks = QGridLayout()
        picks.setHorizontalSpacing(4)
        picks.setVerticalSpacing(0)
        for r, (title, options) in enumerate(self.PRESETS):
            picks.addWidget(label(title, "Meta"), r, 0)
            row_picks = QHBoxLayout()
            row_picks.setSpacing(2)
            for name, spec in options:
                row_picks.addWidget(button(name, "Ghost", lambda _=False, spec=spec: self.apply(spec)))
            row_picks.addStretch()
            picks.addLayout(row_picks, r, 1)
        picks.setColumnStretch(1, 1)
        lay.addLayout(picks)

        self.note = label("", "Meta", wrap=True)
        lay.addWidget(self.note)
        self.recording = False

    def refresh(self) -> None:
        if self.recording:
            return
        hk = Hotkey.parse(self.app.settings.hotkey)
        self.caps.set_keys(hk.names)
        self.note.setText(hk.warning or "Hold to talk, double-tap for hands-free. Any key, combination or mouse side button works.")

    def toggle(self) -> None:
        if self.recording:
            self._stop()
            self.refresh()
            return
        self.recording = True
        self.change.setText("Cancel")
        self.change.setObjectName("Primary")
        self.change.setStyle(self.change.style())
        self.caps.set_keys([], "Press your shortcut…")
        self.note.setText("Press the key, combination or mouse side button you want, then let go. Esc cancels.")
        self.app.hotkey.capture(lambda keys, done: self._keys.emit(keys, done))

    def _stop(self) -> None:
        self.recording = False
        self.app.hotkey.cancel_capture()
        self.change.setText("Change")
        self.change.setObjectName("")
        self.change.setStyle(self.change.style())

    def _on_keys(self, keys: tuple, done: bool) -> None:
        if not self.recording:
            return
        if not done:
            self.caps.set_keys([key_name(k) for k in keys])
            return
        self._stop()
        hotkey, error = Hotkey.from_capture(keys)
        if hotkey is None:
            self.refresh()
            if error:
                self.note.setText(f"⚠ {error}")
            return
        self.apply(str(hotkey))

    def apply(self, spec: str) -> None:
        if self.recording:
            self._stop()
        self.app.update_settings(hotkey=spec)
        self.refresh()

    def hideEvent(self, event) -> None:
        if self.recording:  # never leave the keyboard captured when the page goes away
            self._stop()
        super().hideEvent(event)


class SettingsPage(QWidget):
    def __init__(self, app: "HerroApp"):
        super().__init__()
        self.app = app
        self.setObjectName("Page")
        outer = QVBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)
        body = QWidget()
        lay = QVBoxLayout(body)
        lay.setContentsMargins(32, 28, 32, 28)
        lay.setSpacing(14)
        lay.addWidget(label("Settings", "H1"))

        c = card()
        form = QFormLayout(c)
        form.setContentsMargins(18, 16, 18, 16)
        form.setHorizontalSpacing(24)
        form.setVerticalSpacing(12)
        form.setLabelAlignment(Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignTop)

        self.shortcut = ShortcutRecorder(app)
        self.mic = QComboBox()
        self.device = QComboBox()
        for k, v in DEVICES.items():
            self.device.addItem(v, k)
        for combo in (self.mic, self.device):
            combo.setMinimumWidth(280)
            combo.currentIndexChanged.connect(self.commit)
        shortcut_label = label("Dictation shortcut")
        shortcut_label.setContentsMargins(0, 7, 0, 0)
        form.addRow(shortcut_label, self.shortcut)
        for text, widget in [("Microphone", self.mic), ("Speech model runs on", self.device)]:
            row_label = label(text)
            row_label.setContentsMargins(0, 7, 0, 0)
            form.addRow(row_label, widget)
        lay.addWidget(c)

        c2 = card()
        v = QVBoxLayout(c2)
        v.setContentsMargins(18, 16, 18, 16)
        v.setSpacing(10)
        self.checks = {}
        for key, text in [
            ("remove_fillers", "Remove filler words (um, uh)"),
            ("trailing_space", "Add a space after each dictation"),
            ("keep_mic_warm", "Keep the microphone ready for a minute after each dictation "
                               "(so the next one never clips the first word)"),
            ("smart_target", "If I'm not typing in a text field, use the one nearest my mouse pointer"),
            ("match_context", "Match capitals, punctuation and spacing to the text around the cursor"),
            ("mute_audio", "Mute music and other audio while I dictate"),
            ("restore_clipboard", "Restore my clipboard after pasting"),
            ("sounds", "Play start and stop sounds"),
            ("launch_at_login", "Start Herro when I sign in to Windows"),
        ]:
            cb = QCheckBox(text)
            cb.toggled.connect(self.commit)
            v.addWidget(cb)
            self.checks[key] = cb
        lay.addWidget(c2)

        c3 = card()
        v3 = QVBoxLayout(c3)
        v3.setContentsMargins(18, 16, 18, 16)
        v3.setSpacing(8)
        v3.addWidget(label("Model", "H2"))
        v3.addWidget(label(
            "NVIDIA Parakeet TDT 0.6B v3 (ONNX export), running on this computer. Audio never leaves it.",
            "Muted", wrap=True))
        self.model_info = label("", "Muted", wrap=True)
        v3.addWidget(self.model_info)
        v3.addSpacing(4)
        row = QHBoxLayout()
        row.addWidget(button("Open data folder", slot=lambda: os.startfile(APP_DIR)))
        row.addWidget(button("Clear history", "Danger", self.clear_history))
        row.addStretch()
        v3.addLayout(row)
        lay.addWidget(c3)
        lay.addStretch()
        outer.addWidget(scroll_page(body))
        self._loading = False

    def refresh(self) -> None:
        self._loading = True
        s = self.app.settings
        self.shortcut.refresh()
        self.device.setCurrentIndex(self.device.findData(s.device))
        self.mic.clear()
        self.mic.addItem("Windows default", "")
        try:
            for name in audio.input_devices():
                self.mic.addItem(name, name)
        except Exception:  # noqa: BLE001 - device enumeration can fail on driver issues
            pass
        idx = self.mic.findData(s.microphone)
        if idx < 0:
            self.mic.addItem(f"{s.microphone} (not connected)", s.microphone)
            idx = self.mic.count() - 1
        self.mic.setCurrentIndex(idx)
        for key, cb in self.checks.items():
            cb.setChecked(getattr(s, key))
        self.model_info.setText(f"Status: {self.app.engine_status}")
        self._loading = False

    def commit(self) -> None:
        if self._loading:
            return
        self.app.update_settings(
            device=self.device.currentData(),
            microphone=self.mic.currentData() or "",
            **{k: cb.isChecked() for k, cb in self.checks.items()},
        )

    def clear_history(self) -> None:
        if QMessageBox.question(self, "Clear history", "Delete every saved dictation? This can't be undone.") == \
                QMessageBox.StandardButton.Yes:
            self.app.store.clear_history()
            self.app.window.home.refresh()


class MainWindow(QMainWindow):
    def __init__(self, app: "HerroApp"):
        super().__init__()
        self.app = app
        self.setWindowTitle("Herro")
        self.resize(980, 700)
        self.setMinimumSize(840, 520)

        root = QWidget()
        h = QHBoxLayout(root)
        h.setContentsMargins(0, 0, 0, 0)
        h.setSpacing(0)

        side = QFrame()
        side.setObjectName("Sidebar")
        side.setFixedWidth(210)
        sl = QVBoxLayout(side)
        sl.setContentsMargins(14, 22, 14, 18)
        sl.setSpacing(4)
        brand = QHBoxLayout()
        logo = QLabel()
        pm = icon_pixmap(90)
        pm.setDevicePixelRatio(3)  # 30 px logical, crisp at any display scale
        logo.setPixmap(pm)
        brand.addWidget(logo)
        brand.addWidget(label("herro", "Wordmark"))
        brand.addStretch()
        sl.addLayout(brand)
        sl.addSpacing(18)

        self.stack = QStackedWidget()
        self.home = HomePage(app)
        self.dictionary = DictionaryPage(app)
        self.settings = SettingsPage(app)
        self.nav = QButtonGroup(self)
        for i, (name, page) in enumerate([("Home", self.home), ("Dictionary", self.dictionary), ("Settings", self.settings)]):
            b = button(name, "NavButton")
            b.setCheckable(True)
            b.clicked.connect(lambda _=False, i=i: self.show_page(i))
            self.nav.addButton(b, i)
            sl.addWidget(b)
            self.stack.addWidget(page)
        sl.addStretch()
        self.status = label("", "Status", wrap=True)
        sl.addWidget(self.status)

        h.addWidget(side)
        h.addWidget(self.stack, 1)
        self.setCentralWidget(root)
        self.show_page(0)

    def show_page(self, i: int) -> None:
        self.nav.button(i).setChecked(True)
        self.stack.setCurrentIndex(i)
        self.stack.currentWidget().refresh()

    def set_status(self, text: str) -> None:
        self.status.setText(f"● {text}")
        self.settings.model_info.setText(f"Status: {text}")

    def refresh_current(self) -> None:
        page = self.stack.currentWidget()
        if page is not self.settings:  # don't rebuild the form while it's being edited
            page.refresh()

    def closeEvent(self, event) -> None:
        if self.app.quitting:
            event.accept()
            return
        event.ignore()
        self.hide()
        self.app.notify_hidden()
