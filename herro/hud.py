"""The floating pill that shows the live waveform. It never takes focus."""
from __future__ import annotations

import ctypes
from ctypes import wintypes
import math
from collections import deque

from PySide6.QtCore import QRectF, Qt, QTimer
from PySide6.QtGui import QColor, QCursor, QFont, QFontMetrics, QGuiApplication, QPainter, QPen
from PySide6.QtWidgets import QWidget

BARS = 10
PILL_H = 30
BG = QColor("#000000")
BORDER = QColor("#30302f")
SOFT = QColor("#ffffff")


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
        self._font = QFont(QGuiApplication.font())
        self._font.setFamilies(["Figtree", "Segoe UI"])
        self._font.setPixelSize(15)
        self._font.setWeight(QFont.Weight.Normal)
        if hasattr(self._font, "setFeature"):
            self._font.setFeature(QFont.Tag.fromString("salt"), 1)

    # public API ------------------------------------------------------------
    def listening(self, locked: bool = False, command: bool = False) -> None:
        self._command = command
        if self._mode not in ("listening", "locked"):
            self._levels.extend([0.0] * BARS)
        self._show("locked" if locked else "listening", 103 if locked or command else 73)

    def working(self) -> None:
        self._show("working", 98)

    def message(self, text: str, ms: int = 1800) -> None:
        self._message = text
        screen = QGuiApplication.screenAt(QCursor.pos()) or QGuiApplication.primaryScreen()
        available = screen.availableGeometry().width() - 48 if screen else 600
        width = QFontMetrics(self._font).horizontalAdvance(text) + 28
        self._show("message", min(max(91, width), max(91, min(600, available))))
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
        p.setPen(QPen(BORDER, 1))
        p.setBrush(BG)
        p.drawRoundedRect(r, r.height() / 2, r.height() / 2)
        p.setPen(Qt.PenStyle.NoPen)

        if self._mode in ("listening", "locked"):
            # The ten white bars match Flow's compact recording indicator.
            # Hands-free retains a status glyph; this window remains input-transparent.
            bw, gap = 2.0, 2.0
            wave_width = BARS * bw + (BARS - 1) * gap
            has_label = getattr(self, "_command", False)
            x0 = 13.0 if self._mode == "locked" or has_label else (r.width() - wave_width) / 2
            for i, lvl in enumerate(self._levels):
                h = 3 + lvl * 15
                p.setBrush(SOFT)
                p.drawRoundedRect(QRectF(x0 + i * (bw + gap), r.center().y() - h / 2, bw, h), 1.5, 1.5)
            if self._mode == "locked":
                cx, cy = r.right() - 21, r.center().y()
                p.setPen(QPen(SOFT, 1.4))
                p.setBrush(Qt.BrushStyle.NoBrush)
                p.drawEllipse(QRectF(cx - 8, cy - 8, 16, 16))
                p.setPen(Qt.PenStyle.NoPen)
                p.setBrush(SOFT)
                p.drawRoundedRect(QRectF(cx - 3, cy - 3, 6, 6), 0.8, 0.8)
            elif has_label:
                p.setPen(SOFT)
                p.setFont(self._font)
                p.drawText(QRectF(61, 0, 32, r.height()), Qt.AlignmentFlag.AlignCenter, "Edit")
        elif self._mode == "working":
            # Flow's processing state keeps the waveform and adds eight spokes.
            bw, gap, x0 = 2.0, 2.0, 13.0
            for i in range(BARS):
                h = 3 + 5 * (0.5 + 0.5 * math.sin(self._phase * 4 - i * 0.6))
                p.setBrush(SOFT)
                p.drawRoundedRect(QRectF(x0 + i * (bw + gap), r.center().y() - h / 2, bw, h), 1, 1)
            for i in range(8):
                a = 0.2 + 0.8 * ((i / 8 - self._phase / 1.1) % 1)
                c = QColor(SOFT)
                c.setAlphaF(a)
                p.save()
                p.translate(r.right() - 20, r.center().y())
                p.rotate(i * 45)
                p.setBrush(c)
                p.drawRoundedRect(QRectF(-1, -8, 2, 5), 1, 1)
                p.restore()
        elif self._mode == "message":
            p.setPen(SOFT)
            p.setFont(self._font)
            text = QFontMetrics(self._font).elidedText(self._message, Qt.TextElideMode.ElideRight, self.width() - 28)
            p.drawText(r, Qt.AlignmentFlag.AlignCenter, text)
        p.end()
