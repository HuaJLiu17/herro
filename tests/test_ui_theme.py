"""Qt-only presentation regressions; no native input, models or user profile."""
import os

os.environ.setdefault('QT_QPA_PLATFORM', 'offscreen')

import pytest
from PySide6.QtCore import QPoint, Qt
from PySide6.QtGui import QFontInfo, QPalette
from PySide6.QtTest import QTest
from PySide6.QtWidgets import QApplication, QSpinBox

from herro import theme
from herro.ui import _HistoryBody, _WrappingCheckBox


@pytest.fixture
def qapp(tmp_path, monkeypatch):
    app = QApplication.instance() or QApplication([])
    if app.platformName() != 'offscreen':
        pytest.skip('Presentation interaction checks require the offscreen platform')
    monkeypatch.setattr(theme, 'APP_DIR', tmp_path)
    yield app
    app.processEvents()


def test_wrapped_setting_keeps_full_label_and_native_click_and_keyboard_behavior(qapp):
    qapp.setStyleSheet(theme.stylesheet(theme.LIGHT))
    text = ('Keep the microphone ready for a minute after each dictation '
            '(so the next one never clips the first word)')
    check = _WrappingCheckBox(text)
    assert check.heightForWidth(220) > check.heightForWidth(800)
    check.resize(220, check.heightForWidth(220))
    check.show()
    qapp.processEvents()
    toggles = []
    check.toggled.connect(toggles.append)
    # Send Qt events directly to this offscreen widget, including the bottom
    # wrapped line; no operating-system mouse or keyboard input is generated.
    QTest.mouseClick(check, Qt.MouseButton.LeftButton, pos=QPoint(120, check.height() - 3))
    assert check.isChecked() and check.text() == text
    QTest.keyClick(check, Qt.Key.Key_Space)
    assert not check.isChecked() and toggles == [True, False]
    check.close()
    check.deleteLater()


@pytest.mark.parametrize('colors', [theme.LIGHT, theme.DARK])
def test_spin_controls_use_readable_theme_colors_and_actual_figtree(qapp, colors):
    qapp.setStyleSheet(theme.stylesheet(colors))
    spin = QSpinBox()
    spin.setValue(5)
    spin.setSuffix(' seconds')
    spin.ensurePolished()
    assert spin.palette().color(QPalette.ColorRole.Base).name().lower() == colors['surface'].lower()
    assert spin.palette().color(QPalette.ColorRole.Text).name().lower() == colors['ink'].lower()
    assert QFontInfo(spin.font()).family() == 'Figtree'
    spin.deleteLater()


@pytest.mark.parametrize('name', ['Body', 'Meta'])
def test_history_hints_match_native_after_text_font_and_theme_changes(qapp, name):
    from PySide6.QtGui import QFont
    from PySide6.QtWidgets import QLabel
    text = 'A wrapped history measurement with a long enough sentence. ' * 8
    cached, native = _HistoryBody(text, name), QLabel(text)
    native.setObjectName(name)
    native.setWordWrap(True)
    for colors in (theme.LIGHT, theme.DARK):
        qapp.setStyleSheet(theme.stylesheet(colors))
        for content in (text, 'A replacement sentence. ' * 12):
            for widget in (cached, native):
                widget.setText(content)
                widget.ensurePolished()
            for _ in range(2):
                assert cached.sizeHint() == native.sizeHint()
                assert cached.minimumSizeHint() == native.minimumSizeHint()
                for width in (160, 420, 720):
                    assert cached.heightForWidth(width) == native.heightForWidth(width)
            font = QFont(cached.font())
            font.setPixelSize(19)
            for widget in (cached, native):
                widget.setFont(font)
            assert cached.sizeHint() == native.sizeHint()
            assert cached.minimumSizeHint() == native.minimumSizeHint()
    cached.deleteLater()
    native.deleteLater()
