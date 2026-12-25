"""A visible, non-activating correction countdown with a deny button."""
import math
import time
from PySide6.QtCore import Qt, QTimer
from PySide6.QtGui import QCursor, QGuiApplication
from PySide6.QtWidgets import QWidget, QFrame, QVBoxLayout, QHBoxLayout, QLabel, QPushButton, QProgressBar


class CorrectionToast(QWidget):
    def __init__(self, old, new, scope, seconds, accept, deny, *, remote=False, heartbeat=None):
        super().__init__(None, Qt.WindowType.Dialog | Qt.WindowType.FramelessWindowHint | Qt.WindowType.WindowStaysOnTopHint)
        self.setAttribute(Qt.WidgetAttribute.WA_ShowWithoutActivating)
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground)
        self.setWindowTitle('Herro correction learning')
        self.setObjectName('CorrectionToast')
        self.setMinimumWidth(340)
        self.setMaximumWidth(440)
        self.remaining = float(seconds)
        self.total = seconds
        self.remote = remote
        self.heartbeat_callback = heartbeat
        self._last = time.monotonic()
        self._done = False
        self.accept_callback, self.deny_callback = accept, deny
        layout = QVBoxLayout(self)
        layout.setContentsMargins(0, 0, 0, 0)
        card = QFrame(self)
        card.setObjectName('CorrectionCard')
        layout.addWidget(card)
        content = QVBoxLayout(card)
        content.setContentsMargins(20, 20, 20, 20)
        content.setSpacing(12)
        title = QLabel(f'Remember “{old}” → “{new}”?')
        title.setObjectName('CorrectionTitle')
        title.setTextFormat(Qt.TextFormat.PlainText)
        title.setWordWrap(True)
        content.addWidget(title)
        details = QLabel(('All apps.' if scope == 'global' else f'Only in {scope}.') + ' Stored on this PC.')
        details.setObjectName('CorrectionDetails')
        details.setTextFormat(Qt.TextFormat.PlainText)
        details.setWordWrap(True)
        content.addWidget(details)
        self.countdown = QLabel()
        self.countdown.setObjectName('CorrectionCountdown')
        content.addWidget(self.countdown)
        self.progress = QProgressBar()
        self.progress.setRange(0, round(seconds * 10))
        self.progress.setTextVisible(False)
        self.progress.setFixedHeight(3)
        content.addWidget(self.progress)
        row = QHBoxLayout()
        row.setContentsMargins(0, 8, 0, 0)
        row.setSpacing(8)
        save = QPushButton('Remember now')
        save.setObjectName('CorrectionRemember')
        save.clicked.connect(self.accept)
        cancel = QPushButton('Deny')
        cancel.setObjectName('CorrectionDeny')
        cancel.clicked.connect(self.deny)
        row.addWidget(save)
        row.addWidget(cancel)
        content.addLayout(row)
        # Flow's desktop status notifications use a black card in both themes.
        # Herro's existing learning controls keep their meaning inside that style.
        self.setStyleSheet('''
            QWidget#CorrectionToast { background: transparent; }
            QFrame#CorrectionCard { background: #000000; border: 1px solid #30302f; border-radius: 24px; }
            QWidget#CorrectionToast QLabel { background: transparent; border: none;
                color: #fcfcfb; font-family: 'Figtree', 'Segoe UI'; font-size: 15px; font-weight: 400; }
            QWidget#CorrectionToast QLabel#CorrectionTitle { font-weight: 600; }
            QWidget#CorrectionToast QLabel#CorrectionDetails,
            QWidget#CorrectionToast QLabel#CorrectionCountdown { color: #b3b2ad; }
            QWidget#CorrectionToast QProgressBar { background: #30302f; border: none; border-radius: 1px; }
            QWidget#CorrectionToast QProgressBar::chunk { background: #fcfcfb; border-radius: 1px; }
            QWidget#CorrectionToast QPushButton { font-family: 'Figtree', 'Segoe UI'; font-size: 15px;
                font-weight: 600; border-radius: 8px; padding: 8px 12px; min-height: 20px; }
            QPushButton#CorrectionRemember { background: #fcfcfb; color: #1a1a1a; border: 1px solid #fcfcfb; }
            QPushButton#CorrectionRemember:hover { background: #eeebe3; border-color: #eeebe3; }
            QPushButton#CorrectionDeny { background: #000000; color: #fcfcfb; border: 1px solid #30302f; }
            QPushButton#CorrectionDeny:hover { background: #202020; }
        ''')
        self.timer = QTimer(self)
        self.timer.timeout.connect(self.tick)
        self.timer.start(100)
        self.render()

    def render(self):
        self.countdown.setText(f'Auto-accept in {math.ceil(self.remaining)} seconds')
        self.progress.setValue(round(self.remaining * 10))

    def tick(self):
        if self.remote:
            # Visibility/liveness is presentation state. The Rust owner counts
            # eligible intervals and decides acceptance; a Qt stall cannot accept.
            if self.heartbeat_callback:
                self.heartbeat_callback(self.isVisible())
            self.render()
            return
        now = time.monotonic()
        elapsed, self._last = now - self._last, now
        # Sleep, a blocked UI, or a hidden toast must not use up the opportunity to deny.
        if self.isVisible() and 0 <= elapsed < 1.5:
            self.remaining = max(0, self.remaining - elapsed)
        self.render()
        if self.remaining <= 0:
            self.accept()

    def set_remaining(self, remaining, total=None):
        self.remaining = max(0.0, float(remaining))
        if total is not None:
            self.total = float(total)
            self.progress.setRange(0, round(self.total * 10))
        self.render()

    def show_countdown(self):
        self.adjustSize()
        screen = QGuiApplication.screenAt(QCursor.pos()) or QGuiApplication.primaryScreen()
        if screen is None:
            return
        rect = screen.availableGeometry()
        self.move(rect.right() - self.width() - 24, rect.bottom() - self.height() - 24)
        self._last = time.monotonic()
        self.show()

    def accept(self):
        if self._done:
            return
        self._done = True
        self.timer.stop()
        try:
            self.accept_callback()
        finally:
            self.close()

    def deny(self):
        if self._done:
            return
        self._done = True
        self.timer.stop()
        try:
            self.deny_callback()
        finally:
            self.close()

    def cancel(self):
        """Shutdown/reconfiguration cancels without learning or recording a rejection."""
        self._done = True
        self.timer.stop()
        self.close()

    def closeEvent(self, event):
        if not self._done:
            self.deny()
        event.accept()
