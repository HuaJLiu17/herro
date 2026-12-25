"""Main window: home (stats + history), dictionary, settings."""
from __future__ import annotations

import datetime as dt
import os
import time
from typing import TYPE_CHECKING

from PySide6.QtCore import QEvent, QRect, QSize, Qt, QTimer, Signal
from PySide6.QtGui import QFont, QGuiApplication, QPalette
from PySide6.QtWidgets import (
    QButtonGroup, QCheckBox, QComboBox, QFormLayout, QFrame, QGridLayout, QHBoxLayout, QLabel, QLineEdit,
    QMainWindow, QMessageBox, QPushButton, QScrollArea, QSizePolicy, QStackedWidget, QStyle,
    QStyleOptionButton, QStylePainter, QVBoxLayout, QWidget,
)

from .config import APP_DIR, DEVICES, SPEECH_MODELS
from .hotkey import Hotkey, key_name
from .store import TYPING_WPM
from .theme import DARK, icon_pixmap, navigation_icon, palette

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


class _HistoryBody(QLabel):
    """Keep Qt's wrapped-text measurements across scroll-layout passes."""

    def __init__(self, text, name='Body'):
        self._height_cache = {}
        self._hint_cache = {}
        super().__init__(text)
        self.setObjectName(name)
        self.setWordWrap(True)

    def sizeHint(self):
        key = ('size', self.logicalDpiY(), self.devicePixelRatioF(), self.layoutDirection())
        if key not in self._hint_cache:
            if len(self._hint_cache) >= 8:
                self._hint_cache.clear()
            self._hint_cache[key] = super().sizeHint()
        return QSize(self._hint_cache[key])

    def minimumSizeHint(self):
        key = ('minimum', self.logicalDpiY(), self.devicePixelRatioF(), self.layoutDirection())
        if key not in self._hint_cache:
            if len(self._hint_cache) >= 8:
                self._hint_cache.clear()
            self._hint_cache[key] = super().minimumSizeHint()
        return QSize(self._hint_cache[key])

    def setText(self, text):
        self._height_cache.clear()
        self._hint_cache.clear()
        super().setText(text)

    def heightForWidth(self, width):
        key = (width, self.logicalDpiY(), self.devicePixelRatioF(), self.layoutDirection())
        if key not in self._height_cache:
            if len(self._height_cache) >= 8:
                self._height_cache.clear()
            self._height_cache[key] = super().heightForWidth(width)
        return self._height_cache[key]

    def changeEvent(self, event):
        # Cards keep their text for their lifetime; theme/font changes still
        # need fresh native measurements, just as a different window width does.
        if event.type() in (QEvent.Type.FontChange, QEvent.Type.ApplicationFontChange,
                            QEvent.Type.StyleChange, QEvent.Type.ContentsRectChange,
                            QEvent.Type.LayoutDirectionChange, QEvent.Type.ScreenChangeInternal):
            self._height_cache.clear()
            self._hint_cache.clear()
        super().changeEvent(event)


class _WrappingCheckBox(QCheckBox):
    """Native checkbox interaction with a readable label at narrow widths."""

    def __init__(self, text):
        super().__init__(text)
        policy = QSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Preferred)
        policy.setHeightForWidth(True)
        self.setSizePolicy(policy)

    def hasHeightForWidth(self):
        return True

    def _indicator_space(self):
        return (self.style().pixelMetric(QStyle.PixelMetric.PM_IndicatorWidth, None, self)
                + self.style().pixelMetric(QStyle.PixelMetric.PM_CheckBoxLabelSpacing, None, self))

    def heightForWidth(self, width):
        bounds = self.fontMetrics().boundingRect(
            QRect(0, 0, max(1, width - self._indicator_space()), 100000),
            Qt.TextFlag.TextWordWrap | Qt.TextFlag.TextShowMnemonic, self.text())
        return max(20, bounds.height() + 2)

    def minimumSizeHint(self):
        word = max((self.fontMetrics().horizontalAdvance(word) for word in self.text().split()), default=0)
        return QSize(word + self._indicator_space(), 20)

    def sizeHint(self):
        width = min(360, super().sizeHint().width())
        return QSize(width, self.heightForWidth(width))

    def hitButton(self, position):
        return self.rect().contains(position)

    def paintEvent(self, event):
        option = QStyleOptionButton()
        self.initStyleOption(option)
        text_rect = self.style().subElementRect(QStyle.SubElement.SE_CheckBoxContents, option, self)
        option.text = ''
        painter = QStylePainter(self)
        painter.drawControl(QStyle.ControlElement.CE_CheckBox, option)
        painter.drawItemText(text_rect, Qt.TextFlag.TextWordWrap | Qt.TextFlag.TextShowMnemonic
                             | Qt.AlignmentFlag.AlignVCenter, option.palette, self.isEnabled(),
                             self.text(), QPalette.ColorRole.WindowText)


class HomePage(QWidget):
    def __init__(self, app: "HerroApp"):
        super().__init__()
        self.app = app
        self._history_render_epoch = 0
        self._history_render_signature = None
        self.setObjectName("Page")
        outer = QVBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)
        body = QWidget()
        lay = QVBoxLayout(body)
        lay.setContentsMargins(40, 40, 40, 24)
        lay.setSpacing(24)

        lay.addWidget(label("Welcome back", "H1"))

        hint = card("Hint")
        hl = QHBoxLayout(hint)
        hl.setContentsMargins(16, 12, 16, 12)
        self.hint_text = label("", wrap=True)
        self.hint_text.setTextFormat(Qt.TextFormat.RichText)
        hl.addWidget(self.hint_text, 1)
        lay.addWidget(hint)

        self._stats_panel = card('StatsPanel')
        stats = self._stats_layout = QGridLayout(self._stats_panel)
        stats.setContentsMargins(24, 24, 24, 24)
        stats.setSpacing(16)
        self._stat_blocks = []
        self.stat_labels = {}
        for col, (key, title) in enumerate(
            [("words", "words dictated"), ("wpm", "average wpm"), ("sessions", "dictations"), ("saved_min", "minutes saved*")]
        ):
            c = QWidget()
            cl = QVBoxLayout(c)
            cl.setContentsMargins(0, 0, 0, 0)
            cl.setSpacing(4)
            value = label("0", "StatValue")
            value_font = QFont(value.font())
            value_font.setLetterSpacing(QFont.SpacingType.AbsoluteSpacing, -1.12)
            value.setFont(value_font)
            cl.addWidget(value)
            cl.addWidget(label(title, "StatLabel", wrap=True))
            stats.addWidget(c, 0, col)
            self._stat_blocks.append(c)
            self.stat_labels[key] = value
        self._stats_note = label(f"*compared with typing at {TYPING_WPM} words per minute", "Meta", wrap=True)

        self._history_pane = QWidget()
        history_lay = QVBoxLayout(self._history_pane)
        history_lay.setContentsMargins(0, 0, 0, 0)
        history_lay.setSpacing(16)

        head = QHBoxLayout()
        head.addWidget(label("History", "H2"))
        head.addStretch()
        self.search = QLineEdit(placeholderText="Search history")
        self.search.setClearButtonEnabled(True)
        self.search.setFixedWidth(240)
        self._search_timer = QTimer(self, singleShot=True, interval=200, timeout=self._refresh_list)
        self.search.textChanged.connect(lambda _: self._search_timer.start())
        head.addWidget(self.search)
        history_lay.addLayout(head)

        if getattr(self.app, 'rust_mode', False):
            self._history_mount = QVBoxLayout()
            self._history_mount.setContentsMargins(0, 0, 0, 0)
            self._history_mount.setSpacing(0)
            self._history_container = QWidget()
            self._history_container.setObjectName('HistoryList')
            self.list_layout = QVBoxLayout(self._history_container)
            self.list_layout.setContentsMargins(0, 0, 0, 0)
            self.list_layout.setSpacing(0)
            self._history_mount.addWidget(self._history_container)
            history_lay.addLayout(self._history_mount)
            self._history_staging = None
        else:
            self.list_layout = QVBoxLayout()
            self.list_layout.setSpacing(8)
            history_lay.addLayout(self.list_layout)
        history_lay.addStretch()
        self._home_columns = QGridLayout()
        self._home_columns.setContentsMargins(0, 0, 0, 0)
        self._home_columns.setSpacing(24)
        self._wide_home = None
        lay.addLayout(self._home_columns)
        lay.addStretch()
        body.setMaximumWidth(1126)  # measured1046pxcontent plus40pxpagepadding on each side
        area = scroll_page(body)
        area.setAlignment(Qt.AlignmentFlag.AlignHCenter | Qt.AlignmentFlag.AlignTop)
        outer.addWidget(area)
        self._update_home_columns()

    def _update_home_columns(self) -> None:
        available = max(0, min(self.width(), 1126) - 80)
        wide = available >= max(680, self._history_pane.minimumSizeHint().width() + 274)
        if wide == self._wide_home:
            return
        self._wide_home = wide
        self._home_columns.removeWidget(self._history_pane)
        self._home_columns.removeWidget(self._stats_panel)
        self._stats_panel.setMinimumWidth(250 if wide else 0)
        self._stats_panel.setMaximumWidth(250 if wide else 16777215)
        self._home_columns.setColumnStretch(0, 1)
        self._home_columns.setColumnStretch(1, 0)
        if wide:
            self._home_columns.addWidget(self._history_pane, 0, 0)
            self._home_columns.addWidget(self._stats_panel, 0, 1, Qt.AlignmentFlag.AlignTop)
        else:
            self._home_columns.addWidget(self._stats_panel, 0, 0)
            self._home_columns.addWidget(self._history_pane, 1, 0)
        for index, block in enumerate(self._stat_blocks):
            self._stats_layout.removeWidget(block)
            self._stats_layout.addWidget(block, index if wide else index // 2, 0 if wide else index % 2)
        self._stats_layout.removeWidget(self._stats_note)
        self._stats_layout.addWidget(self._stats_note, 4 if wide else 2, 0, 1, 1 if wide else 2)
        self._stats_layout.setColumnStretch(0, 1)
        self._stats_layout.setColumnStretch(1, 0 if wide else 1)

    def resizeEvent(self, event) -> None:
        super().resizeEvent(event)
        if hasattr(self, '_home_columns'):
            self._update_home_columns()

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
        self._refresh_list()

    def _refresh_list(self) -> None:
        items = self.app.store.history(self.search.text().strip())
        if getattr(self.app, 'rust_mode', False):
            # A history response can contain hundreds of cards. Build it in
            # small presentation batches so input feedback and the core's UI
            # liveness timer can continue while the page fills. Other caches
            # (dictionary/snippets/stats) must not rebuild identical history.
            signature = (self.search.text().strip(), tuple(
                (item.id, item.created, item.raw, item.text, item.duration,
                 item.latency, item.app, item.speech) for item in items))
            if signature == self._history_render_signature:
                return
            self._history_render_signature = signature
            self._history_render_epoch += 1
            epoch = self._history_render_epoch
            if self._history_staging is not None:
                self._history_staging.deleteLater()
            # Build under a hidden sibling container. Attaching each batch to
            # the live scroll layout repeatedly recomputes every earlier row's
            # wrapped height; publishing one complete container avoids that
            # quadratic work. Keep the old history visible until publication.
            self._history_staging = QWidget(self._history_container.parentWidget())
            self._history_staging.setObjectName('HistoryList')
            self._history_staging.hide()
            self._history_staging_layout = QVBoxLayout(self._history_staging)
            self._history_staging_layout.setContentsMargins(0, 0, 0, 0)
            self._history_staging_layout.setSpacing(0)
            self._history_render_items = items
            self._history_build_index = 0
            self._history_render_index = 0
            self._history_render_day = None
            if not items:
                msg = "Nothing matches that search." if self.search.text() else "Your dictations will show up here."
                self._history_staging_layout.addWidget(label(msg, "Muted"))
                self._publish_history(epoch)
                return
            QTimer.singleShot(0, lambda: self._render_history_batch(epoch))
            return
        clear_layout(self.list_layout)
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

    def _render_history_batch(self, epoch) -> None:
        if epoch != self._history_render_epoch or getattr(self.app, 'quitting', False):
            return
        started = time.perf_counter()
        added = 0
        while self._history_build_index < len(self._history_render_items):
            item = self._history_render_items[self._history_build_index]
            day = day_name(item.created)
            if day != self._history_render_day:
                self._history_staging_layout.addWidget(label(day, "DayHeader"))
                self._history_render_day = day
            row = self._row(item)
            self._history_staging_layout.addWidget(row)
            # Pay each row's polish/text-measurement cost inside the same
            # bounded batch, rather than all at once when it becomes visible.
            row.ensurePolished()
            row.heightForWidth(self._history_container.width())
            self._history_build_index += 1
            added += 1
            # Let fast, short rows share one wake-up; the wall-time budget
            # still yields to input/heartbeat timers after at most one slow row.
            if added >= 24 or time.perf_counter() - started >= .008:
                break
        if self._history_build_index < len(self._history_render_items):
            QTimer.singleShot(0, lambda: self._render_history_batch(epoch))
        else:
            self._publish_history(epoch)

    def _publish_history(self, epoch) -> None:
        if epoch != self._history_render_epoch or self._history_staging is None:
            return
        previous = self._history_container
        self._history_container = self._history_staging
        self._history_staging = None
        self.list_layout = self._history_staging_layout
        self._history_mount.removeWidget(previous)
        self._history_mount.addWidget(self._history_container)
        self._history_container.show()
        previous.hide()
        previous.setParent(None)
        previous.deleteLater()
        self._history_render_index = len(self._history_render_items)
        self._update_home_columns()

    def _row(self, item) -> QFrame:
        c = card()
        c.setProperty('historyRow', True)
        row = QHBoxLayout(c)
        row.setContentsMargins(16, 16, 16, 16)
        row.setSpacing(16)
        when = dt.datetime.fromtimestamp(item.created).strftime("%I:%M %p").lstrip("0")
        timestamp = label(when, "Meta")
        timestamp.setFixedWidth(70)
        row.addWidget(timestamp, 0, Qt.AlignmentFlag.AlignTop)
        v = QVBoxLayout()
        v.setContentsMargins(0, 0, 0, 0)
        v.setSpacing(8)
        row.addLayout(v, 1)
        body = (_HistoryBody(item.text) if getattr(self.app, 'rust_mode', False)
                else label(item.text, "Body", wrap=True))
        body.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
        v.addWidget(body)
        top = QHBoxLayout()
        top.setSpacing(8)
        spoken = f"{item.speech:.1f}s speech" if item.speech is not None else f"{item.duration:.1f}s audio"
        meta = f"{spoken}  ·  {item.latency:.2f}s to text"
        if item.app:
            meta += f"  ·  {item.app}"
        top.addWidget((_HistoryBody(meta, 'Meta') if getattr(self.app, 'rust_mode', False)
                       else label(meta, "Meta", wrap=True)), 1)
        if item.corrected:
            chip = label("corrected", "Chip")
            chip.setToolTip(f"Heard: {item.raw}")
            top.addWidget(chip, 0, Qt.AlignmentFlag.AlignVCenter)

        copy_btn = button("Copy", "Ghost")

        def do_copy():
            QGuiApplication.clipboard().setText(item.text)
            copy_btn.setText("Copied")
            QTimer.singleShot(1200, lambda: copy_btn.setText("Copy"))

        copy_btn.clicked.connect(do_copy)
        top.addWidget(copy_btn)
        top.addWidget(button("Review", "Ghost", lambda: self.app.review_text(item.raw, item.text)))
        top.addWidget(button("Delete", "Ghost", lambda: (self.app.store.delete_history(item.id), self.refresh())))
        v.addLayout(top)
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
        lay.setContentsMargins(40, 40, 40, 24)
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
        aliases = self.aliases.text()
        if getattr(self.app, 'rust_mode', False):
            future = self.app.store.upsert_word(word, aliases)

            def complete(result):
                if result.exception():
                    self.word.setToolTip(str(result.exception()))
                    return
                if self.word.text().strip() == word and self.aliases.text() == aliases:
                    self.word.clear()
                    self.aliases.clear()
                    self.word.setFocus()
                self.refresh()
            future.add_done_callback(complete)
            return
        self.app.store.upsert_word(word, aliases)
        self.word.clear()
        self.aliases.clear()
        self.word.setFocus()
        self.refresh()

    def run_test(self) -> None:
        text = self.test_in.text().strip()
        if getattr(self.app, 'rust_mode', False):
            if not text:
                self.test_out.setText('')
                return
            # A slower response to earlier input must not replace a newer preview.
            def complete(value):
                if self.test_in.text().strip() == text:
                    result = value.get('text', '') if isinstance(value, dict) else value
                    self.test_out.setText(f'→ {result}')
            self.app.clean_preview(text, complete)
            return
        from .cleanup import clean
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

    def __init__(self, app: "HerroApp", setting: str = "hotkey", getter=None, setter=None):
        super().__init__()
        self.app = app
        self.setting = setting
        self.getter, self.setter = getter, setter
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
        spec = self.getter() if self.getter else getattr(self.app.settings, self.setting, "")
        if not spec:
            self.caps.set_keys([], "Disabled")
            return
        hk = Hotkey.parse(spec)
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
        self._command_was_enabled = self.app.command_hotkey.enabled if self.app.command_hotkey else False
        if self.app.command_hotkey:
            self.app.command_hotkey.enabled = False
        self._quick_states = {k: c.enabled for k, c in getattr(self.app, '_quick_clients', {}).items()}
        for client in getattr(self.app, '_quick_clients', {}).values():
            client.enabled = False
        self.app.hotkey.capture(lambda keys, done: self._keys.emit(keys, done))

    def _stop(self) -> None:
        self.recording = False
        self.app.hotkey.cancel_capture()
        if self.app.command_hotkey:
            self.app.command_hotkey.enabled = getattr(self, "_command_was_enabled", True)
        for key, enabled in getattr(self, '_quick_states', {}).items():
            if key in self.app._quick_clients:
                self.app._quick_clients[key].enabled = enabled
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
        if getattr(self.app, 'rust_mode', False):
            def validated(result):
                result = result or {}
                spec, error = result.get('spec'), result.get('error', '')
                if spec:
                    self.apply(spec)
                else:
                    self.refresh()
                    if error:
                        self.note.setText(f'⚠ {error}')
            self.app.validate_capture(keys, validated)
            return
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
        try:
            if self.setter:
                self.setter(spec)
            else:
                self.app.update_settings(**{self.setting: spec})
        except ValueError as exc:
            self.note.setText(str(exc))
            return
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
        lay.setContentsMargins(40, 40, 40, 24)
        lay.setSpacing(14)
        lay.addWidget(label("Settings", "H1"))

        c = card()
        form = QFormLayout(c)
        form.setContentsMargins(18, 16, 18, 16)
        form.setHorizontalSpacing(24)
        form.setVerticalSpacing(12)
        form.setLabelAlignment(Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignTop)
        form.setRowWrapPolicy(QFormLayout.RowWrapPolicy.WrapLongRows)
        form.setFieldGrowthPolicy(QFormLayout.FieldGrowthPolicy.AllNonFixedFieldsGrow)

        self.shortcut = ShortcutRecorder(app)
        self.appearance = QComboBox()
        for title, mode in (("System", "system"), ("Light", "light"), ("Dark", "dark")):
            self.appearance.addItem(title, mode)
        self.appearance.setMinimumWidth(280)
        self.appearance.setAccessibleName("Appearance")
        self.appearance.currentIndexChanged.connect(self.change_appearance)
        self.mic = QComboBox()
        self.speech_model = QComboBox()
        for k, v in SPEECH_MODELS.items():
            self.speech_model.addItem(v, k)
        self.speech_language = QComboBox()
        self.speech_language.setEditable(True)
        for code, name in [("auto", "Auto detect"), ("en", "English"), ("es", "Spanish"),
                           ("zh", "Chinese"), ("fr", "French"), ("de", "German"),
                           ("hi", "Hindi"), ("ar", "Arabic"), ("ja", "Japanese"),
                           ("ko", "Korean"), ("pt", "Portuguese"), ("ru", "Russian")]:
            self.speech_language.addItem(name, code)
        self.speech_language.setToolTip("For Whisper Turbo. Choose Auto detect or type a language code, such as it for Italian.")
        self.device = QComboBox()
        for k, v in DEVICES.items():
            self.device.addItem(v, k)
        for combo in (self.mic, self.device, self.speech_model):
            combo.setMinimumWidth(280)
            combo.currentIndexChanged.connect(self.commit)
        self.speech_language.setMinimumWidth(280)
        self.speech_language.activated.connect(self.commit)
        self.speech_language.lineEdit().editingFinished.connect(self.commit)
        shortcut_label = label("Dictation shortcut")
        shortcut_label.setContentsMargins(0, 7, 0, 0)
        form.addRow(shortcut_label, self.shortcut)
        for text, widget in [("Appearance", self.appearance), ("Microphone", self.mic), ("Speech model", self.speech_model),
                             ("Whisper language", self.speech_language),
                             ("Speech model runs on", self.device)]:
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
            cb = _WrappingCheckBox(text)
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
            "Speech recognition runs on this computer. Audio never leaves it. "
            "Bark Pro recognizes English and uses CPU on AMD/Intel GPUs. "
            "Whisper Turbo supports broader multilingual dictation using CPU int8.",
            "Muted", wrap=True))
        self.model_info = label("", "Muted", wrap=True)
        v3.addWidget(self.model_info)
        v3.addSpacing(4)
        row = QHBoxLayout()
        row.addWidget(button("Open data folder", slot=lambda: os.startfile(getattr(self.app, 'profile', APP_DIR))))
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
        self.speech_model.setCurrentIndex(self.speech_model.findData(s.speech_model))
        language_index = self.speech_language.findData(s.speech_language)
        self.speech_language.setCurrentIndex(language_index)
        if language_index < 0:
            self.speech_language.setEditText(s.speech_language)
        self.speech_language.setEnabled(s.speech_model == "whisper_turbo")
        self.appearance.setCurrentIndex(max(0, self.appearance.findData(s.appearance)))
        self.device.setCurrentIndex(self.device.findData(s.device))
        self.mic.clear()
        self.mic.addItem("Windows default", "")
        try:
            if getattr(self.app, 'rust_mode', False):
                names = self.app.input_devices()
            else:
                from .audio import input_devices
                names = input_devices()
            for name in names:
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

    def change_appearance(self) -> None:
        if not getattr(self, '_loading', True):
            self.app.update_settings(appearance=self.appearance.currentData())

    def commit(self) -> None:
        if self._loading:
            return
        language_text = self.speech_language.currentText().strip()
        language = (self.speech_language.currentData()
                    if language_text == self.speech_language.itemText(self.speech_language.currentIndex())
                    else language_text.lower()) or "auto"
        if not language.isalpha() or len(language) > 4 or len(language) < 2:
            self.model_info.setText("Choose a Whisper language from the list, or enter a language code such as it.")
            return
        self.app.update_settings(
            speech_model=self.speech_model.currentData(),
            speech_language=language,
            device=self.device.currentData(),
            microphone=self.mic.currentData() or "",
            **{k: cb.isChecked() for k, cb in self.checks.items()},
        )
        self.speech_language.setEnabled(self.speech_model.currentData() == "whisper_turbo")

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
        self.resize(1120, 780)
        self.setMinimumSize(840, 520)

        root = QWidget()
        root.setObjectName('MainSurface')
        h = QHBoxLayout(root)
        h.setContentsMargins(0, 0, 0, 0)
        h.setSpacing(0)

        side = QFrame()
        side.setObjectName("Sidebar")
        side.setFixedWidth(216)
        sl = QVBoxLayout(side)
        sl.setContentsMargins(12, 12, 12, 12)
        sl.setSpacing(4)
        brand = QHBoxLayout()
        logo = QLabel()
        colors = palette()
        pm = icon_pixmap(90, colors['lavender'], colors['accent_text'])
        pm.setDevicePixelRatio(3)  # 30 px logical, crisp at any display scale
        logo.setPixmap(pm)
        brand.addWidget(logo)
        brand.addWidget(label("Herro", "Wordmark"))
        brand.addStretch()
        sl.addLayout(brand)
        sl.addSpacing(10)

        self.stack = QStackedWidget()
        self.home = HomePage(app)
        self._pages = {0: self.home}
        self.nav = QButtonGroup(self)
        for i, name in enumerate(("Home", "Dictionary", "Settings", "Writing", "Snippets", "Scratchpad", "Accuracy")):
            page = self.home if i == 0 else QWidget()
            b = button(name, "NavButton")
            b.setIcon(navigation_icon(name, colors))
            b.setIconSize(QSize(20, 20))
            b.setCheckable(True)
            b.clicked.connect(lambda _=False, i=i: self.show_page(i))
            self.nav.addButton(b, i)
            if i != 2:
                sl.addWidget(b)
            self.stack.addWidget(page)
            scroll = page.findChild(QScrollArea)
            body_layout = scroll.widget().layout() if scroll else page.layout()
            if body_layout:
                body_layout.setContentsMargins(40, 40, 40, 24)
        sl.addStretch()
        footer = QHBoxLayout()
        footer.setSpacing(4)
        footer.addWidget(self.nav.button(2), 1)
        self.theme_toggle = button('', 'ThemeToggle', self.toggle_appearance)
        self.theme_toggle.setFixedSize(36, 36)
        self.theme_toggle.setIconSize(QSize(20, 20))
        self.theme_toggle.setCheckable(True)
        footer.addWidget(self.theme_toggle)
        sl.addLayout(footer)
        self.status = label("", "Status", wrap=True)
        sl.addWidget(self.status)

        h.addWidget(side)
        content = QFrame()
        content.setObjectName('ContentPanel')
        content_layout = QVBoxLayout(content)
        content_layout.setContentsMargins(1, 1, 1, 1)
        content_layout.addWidget(self.stack)
        h.addWidget(content, 1)
        h.setContentsMargins(0, 0, 8, 8)
        self.setCentralWidget(root)
        self.refresh_appearance()
        self.show_page(0)

    def refresh_appearance(self):
        dark = palette()['bg'] == DARK['bg']
        action = 'Switch to light mode' if dark else 'Switch to dark mode'
        self.theme_toggle.setIcon(navigation_icon('Sun' if dark else 'Moon'))
        self.theme_toggle.setChecked(dark)
        self.theme_toggle.setToolTip(action)
        self.theme_toggle.setAccessibleName(action)

    def toggle_appearance(self):
        mode = 'light' if palette()['bg'] == DARK['bg'] else 'dark'
        result = self.app.update_settings(appearance=mode)
        if hasattr(result, 'add_done_callback'):
            self.theme_toggle.setEnabled(False)
            result.add_done_callback(lambda _: self.theme_toggle.setEnabled(True))

    def _page(self, index):
        if index not in self._pages:
            if index == 1:
                page = DictionaryPage(self.app)
            elif index == 2:
                page = SettingsPage(self.app)
            elif index == 6:
                from .accuracy_ui import AccuracyPage
                page = AccuracyPage(self.app)
            else:
                from .writing_ui import WritingPage, SnippetsPage, ScratchpadPage
                page = {3: WritingPage, 4: SnippetsPage, 5: ScratchpadPage}[index](self.app)
            scroll = page.findChild(QScrollArea)
            body_layout = scroll.widget().layout() if scroll else page.layout()
            if body_layout:
                body_layout.setContentsMargins(40, 40, 40, 24)
            placeholder = self.stack.widget(index)
            self.stack.removeWidget(placeholder)
            self.stack.insertWidget(index, page)
            placeholder.deleteLater()
            self._pages[index] = page
        return self._pages[index]

    dictionary = property(lambda self: self._page(1))
    settings = property(lambda self: self._page(2))
    writing = property(lambda self: self._page(3))
    snippets = property(lambda self: self._page(4))
    scratchpad = property(lambda self: self._page(5))
    accuracy = property(lambda self: self._page(6))

    def show_page(self, i: int) -> None:
        self._page(i)
        self.nav.button(i).setChecked(True)
        self.stack.setCurrentIndex(i)
        self.stack.currentWidget().refresh()

    def changeEvent(self, event) -> None:
        super().changeEvent(event)
        if event.type() in (QEvent.Type.StyleChange, QEvent.Type.PaletteChange,
                            QEvent.Type.ApplicationPaletteChange) and hasattr(self, 'nav'):
            colors = {'ink': self.palette().color(QPalette.ColorRole.WindowText).name()}
            for nav_button in self.nav.buttons():
                nav_button.setIcon(navigation_icon(nav_button.text(), colors))
            if hasattr(self, 'theme_toggle'):
                self.refresh_appearance()

    def set_status(self, text: str) -> None:
        self.status.setText(f"● {text}")
        if 2 in self._pages:
            self.settings.model_info.setText(f"Status: {text}")

    def refresh_current(self) -> None:
        page = self.stack.currentWidget()
        if self.stack.currentIndex() not in (2, 3, 5):
            page.refresh()

    def closeEvent(self, event) -> None:
        if self.app.quitting:
            event.accept()
            return
        event.ignore()
        self.hide()
        self.app.notify_hidden()
