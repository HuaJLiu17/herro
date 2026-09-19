"""The floating pill that shows the live waveform. It never takes focus."""
from __future__ import annotations

import ctypes
from ctypes import wintypes
import math
from collections import deque

from PySide6.QtCore import QRectF, Qt, QTimer
from PySide6.QtGui import QColor, QCursor, QFont, QFontMetrics, QGuiApplication, QPainter, QPen
from PySide6.QtWidgets import QWidget

BARS = 22
PILL_H = 40
BG = QColor(24, 22, 20, 235)
ACCENT = QColor("#FFB200")  # Chinese Yellow
SOFT = QColor(255, 248, 243)


class Hud(QWidget):
    def __init__(self, level_source):
        super().__init__(
            None,
            Qt.WindowType.Tool
            | Qt.WindowType.FramelessWindowHint
            | Qt.WindowType.WindowStaysOnTopHint
            | Qt.WindowType.WindowDoesNotAcceptFocus
            | Qt.WindowType.WindowTransparentForInput,
        )
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground)
        self.setAttribute(Qt.WidgetAttribute.WA_ShowWithoutActivating)
        self._level_source = level_source  # callable -> current RMS level
        self._levels = deque([0.0] * BARS, maxlen=BARS)
        self._mode = "hidden"  # listening | locked | working | message
        self._message = ""
        self._phase = 0.0
        self._smooth = 0.0
        self._timer = QTimer(self, interval=16, timeout=self._tick)
        self._hide_timer = QTimer(self, singleShot=True, timeout=self.hide_now)
        self._font = QFont("Segoe UI Variable Text", 9)
        self._font.setWeight(QFont.Weight.DemiBold)

    # public API ------------------------------------------------------------
    def listening(self, locked: bool = False) -> None:
        if self._mode not in ("listening", "locked"):
            self._levels.extend([0.0] * BARS)
        self._show("locked" if locked else "listening", 160)

    def working(self) -> None:
        self._show("working", 96)

    def message(self, text: str, ms: int = 1800) -> None:
        self._message = text
        width = QFontMetrics(self._font).horizontalAdvance(text) + 44
        self._show("message", max(120, width))
        self._hide_timer.start(ms)

    def hide_now(self) -> None:
        self._mode = "hidden"
        self._timer.stop()
        self.hide()

    # internals -------------------------------------------------------------
    def _show(self, mode: str, width: int) -> None:
        self._hide_timer.stop()
        self._mode = mode
        screen = QGuiApplication.screenAt(QCursor.pos()) or QGuiApplication.primaryScreen()
        area = screen.availableGeometry()
        self.setGeometry(area.center().x() - width // 2, area.bottom() - PILL_H - 28, width, PILL_H)
        if not self.isVisible():
            self.show()
            self._make_noactivate()
        self._timer.start()
        self.update()

    def _make_noactivate(self) -> None:
        hwnd = wintypes.HWND(int(self.winId()))
        user32 = ctypes.windll.user32
        GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW = -20, 0x08000000, 0x80
        user32.GetWindowLongW.argtypes = [wintypes.HWND, ctypes.c_int]
        user32.GetWindowLongW.restype = ctypes.c_long
        user32.SetWindowLongW.argtypes = [wintypes.HWND, ctypes.c_int, ctypes.c_long]
        user32.SetWindowLongW.restype = ctypes.c_long
        style = user32.GetWindowLongW(hwnd, GWL_EXSTYLE)
        user32.SetWindowLongW(hwnd, GWL_EXSTYLE, style | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW)

    def _tick(self) -> None:
        self._phase += 0.016
        if self._mode in ("listening", "locked"):
            # Map RMS (≈0.003 room noise … 0.15 loud speech) onto 0..1 with a log curve.
            raw = self._level_source()
            target = max(0.0, min(1.0, (math.log10(max(raw, 1e-4)) + 2.5) / 1.7))
            self._smooth += (target - self._smooth) * (0.6 if target > self._smooth else 0.25)
            self._levels.append(self._smooth)
        self.update()

    def paintEvent(self, _event) -> None:
        if self._mode == "hidden":
            return
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        r = QRectF(self.rect()).adjusted(0.5, 0.5, -0.5, -0.5)
        p.setPen(QPen(QColor(255, 255, 255, 28), 1))
        p.setBrush(BG)
        p.drawRoundedRect(r, r.height() / 2, r.height() / 2)
        p.setPen(Qt.PenStyle.NoPen)

        if self._mode in ("listening", "locked"):
            # recording dot
            pulse = 0.55 + 0.45 * math.sin(self._phase * 5)
            dot = QColor(ACCENT)
            dot.setAlphaF(pulse if self._mode == "listening" else 1.0)
            p.setBrush(dot)
            if self._mode == "locked":
                p.drawRoundedRect(QRectF(14, r.center().y() - 5, 10, 10), 2.5, 2.5)  # "stop" square
            else:
                p.drawEllipse(QRectF(14, r.center().y() - 5, 10, 10))
            x0, bw, gap = 34.0, 3.0, 2.6
            for i, lvl in enumerate(self._levels):
                h = 3 + lvl * (r.height() - 16)
                c = QColor(SOFT)
                c.setAlphaF(0.35 + 0.65 * (i + 1) / BARS)
                p.setBrush(c)
                p.drawRoundedRect(QRectF(x0 + i * (bw + gap), r.center().y() - h / 2, bw, h), 1.5, 1.5)
        elif self._mode == "working":
            for i in range(3):
                a = 0.3 + 0.7 * max(0.0, math.sin(self._phase * 7 - i * 0.9))
                c = QColor(ACCENT)
                c.setAlphaF(a)
                p.setBrush(c)
                p.drawEllipse(QRectF(r.center().x() - 17 + i * 14, r.center().y() - 4, 8, 8))
        elif self._mode == "message":
            p.setPen(SOFT)
            p.setFont(self._font)
            p.drawText(r, Qt.AlignmentFlag.AlignCenter, self._message)
        p.end()
