"""Colors, icon and stylesheet."""
from __future__ import annotations

from pathlib import Path

from PySide6.QtCore import QRectF, Qt
from PySide6.QtGui import QColor, QGuiApplication, QIcon, QPainter, QPixmap

from .config import APP_DIR

LIGHT = {
    "bg": "#F5F1EA", "side": "#EDE7DD", "surface": "#FFFDF9", "ink": "#1D1B18", "muted": "#716B61",
    "line": "#E2DBCF", "accent": "#FFB200", "accent_ink": "#241A02", "accent_soft": "#FFEFC7",
    "accent_text": "#8A5A00", "hover": "#E6DFD3", "danger": "#B3261E",
}
DARK = {
    "bg": "#171614", "side": "#1E1D1A", "surface": "#23211E", "ink": "#F1ECE4", "muted": "#A29B90",
    "line": "#37332E", "accent": "#FFB200", "accent_ink": "#241A02", "accent_soft": "#3B2E10",
    "accent_text": "#FFC94D", "hover": "#2C2A26", "danger": "#F2B8B5",
}


def palette() -> dict:
    hints = QGuiApplication.styleHints()
    return DARK if hints.colorScheme() == Qt.ColorScheme.Dark else LIGHT


def icon_pixmap(size: int, accent: str = LIGHT["accent"], mark: str = LIGHT["accent_ink"]) -> QPixmap:
    pm = QPixmap(size, size)
    pm.fill(Qt.GlobalColor.transparent)
    p = QPainter(pm)
    p.setRenderHint(QPainter.RenderHint.Antialiasing)
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(QColor(accent))
    p.drawRoundedRect(QRectF(0, 0, size, size), size * 0.26, size * 0.26)
    p.setBrush(QColor(mark))
    heights = [0.26, 0.54, 0.38]
    w, gap = size * 0.13, size * 0.085
    x0 = (size - (3 * w + 2 * gap)) / 2
    for i, h in enumerate(heights):
        hh = size * h
        p.drawRoundedRect(QRectF(x0 + i * (w + gap), (size - hh) / 2, w, hh), w / 2, w / 2)
    p.end()
    return pm


ICON_SIZES = (16, 20, 24, 32, 40, 48, 64, 128, 256)


def app_icon() -> QIcon:
    icon = QIcon()
    for s in ICON_SIZES:
        icon.addPixmap(icon_pixmap(s))
    return icon


def write_ico(path) -> None:
    """Save a multi-resolution .ico (PNG entries) so Windows never has to rescale one bitmap."""
    import struct

    from PySide6.QtCore import QBuffer, QByteArray, QIODevice

    images = []
    for size in ICON_SIZES:
        data = QByteArray()
        buf = QBuffer(data)
        buf.open(QIODevice.OpenModeFlag.WriteOnly)
        icon_pixmap(size).save(buf, "PNG")
        images.append((size, bytes(data)))
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries, blobs = b"", b""
    for size, png in images:
        dim = 0 if size >= 256 else size
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(png), offset)
        offset += len(png)
        blobs += png
    Path(path).write_bytes(header + entries + blobs)


def _glyphs(c: dict) -> dict:
    """Write the small SVGs the stylesheet references and return their paths."""
    shapes = {
        "chevron": f'<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12" viewBox="0 0 12 12">'
        f'<path d="M3 4.5 6 7.5 9 4.5" fill="none" stroke="{c['muted']}" stroke-width="1.6" '
        f'stroke-linecap="round" stroke-linejoin="round"/></svg>',
        "check": f'<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16">'
        f'<path d="M4 8.2 6.8 11 12 5.4" fill="none" stroke="{c['accent_ink']}" stroke-width="2" '
        f'stroke-linecap="round" stroke-linejoin="round"/></svg>',
    }
    paths = {}
    for name, svg in shapes.items():
        # The colors are part of the name so a palette change never reuses a stale file.
        path = APP_DIR / f"{name}-{c['muted'][1:]}-{c['accent_ink'][1:]}.svg"
        if not path.exists():
            path.write_text(svg, encoding="utf-8")
        paths[name] = path.as_posix()
    return paths


def stylesheet(c: dict) -> str:
    g = _glyphs(c)
    return f"""
    QWidget {{ color: {c['ink']}; font-family: 'Segoe UI Variable Text', 'Segoe UI'; font-size: 10pt; }}
    QMainWindow, #Page {{ background: {c['bg']}; }}
    #Sidebar {{ background: {c['side']}; border-right: 1px solid {c['line']}; }}
    #Wordmark {{ font-family: 'Segoe UI Variable Display', 'Segoe UI'; font-size: 20pt; font-weight: 700; }}
    #Status {{ color: {c['muted']}; font-size: 9pt; }}
    #NavButton {{ text-align: left; padding: 8px 12px; border: none; border-radius: 8px; background: transparent; }}
    #NavButton:hover {{ background: {c['hover']}; }}
    #NavButton:checked {{ background: {c['surface']}; font-weight: 600; }}
    #H1 {{ font-family: 'Segoe UI Variable Display', 'Segoe UI'; font-size: 20pt; font-weight: 650; }}
    #H2 {{ font-size: 11pt; font-weight: 650; }}
    #Muted {{ color: {c['muted']}; }}
    #DayHeader {{ color: {c['muted']}; font-size: 9pt; font-weight: 600; padding: 10px 2px 2px 2px; }}
    #Card {{ background: {c['surface']}; border: 1px solid {c['line']}; border-radius: 12px; }}
    #Hint {{ background: {c['accent_soft']}; border-radius: 12px; }}
    #StatValue {{ font-family: 'Segoe UI Variable Display', 'Segoe UI'; font-size: 18pt; font-weight: 650; }}
    #StatLabel {{ color: {c['muted']}; font-size: 9pt; }}
    #Kbd {{ background: {c['surface']}; border: 1px solid {c['line']}; border-bottom-width: 2px;
            border-radius: 5px; padding: 1px 6px; font-weight: 600; }}
    #Chip {{ background: {c['accent_soft']}; color: {c['accent_text']}; border-radius: 8px; padding: 1px 7px;
             font-size: 8pt; font-weight: 600; }}
    #Meta {{ color: {c['muted']}; font-size: 9pt; }}
    #Body {{ font-size: 10.5pt; }}
    QPushButton {{ background: {c['surface']}; border: 1px solid {c['line']}; border-radius: 8px; padding: 6px 12px; }}
    QPushButton:hover {{ background: {c['hover']}; }}
    QPushButton#Primary {{ background: {c['accent']}; color: {c['accent_ink']}; border: none; font-weight: 600; }}
    QPushButton#Primary:hover {{ background: {c['accent']}; }}
    QPushButton#Ghost {{ background: transparent; border: none; color: {c['muted']}; padding: 3px 8px; }}
    QPushButton#Ghost:hover {{ color: {c['ink']}; background: {c['hover']}; }}
    QPushButton#Danger {{ color: {c['danger']}; }}
    QLineEdit, QComboBox {{ background: {c['surface']}; border: 1px solid {c['line']}; border-radius: 8px;
                           padding: 6px 9px; selection-background-color: {c['accent']};
                           selection-color: {c['accent_ink']}; }}
    QLineEdit:focus, QComboBox:focus {{ border: 1px solid {c['accent']}; }}
    QComboBox::drop-down {{ border: none; width: 28px; }}
    QComboBox::down-arrow {{ image: url({g['chevron']}); width: 12px; height: 12px; }}
    QComboBox QAbstractItemView {{ background: {c['surface']}; border: 1px solid {c['line']};
                                   selection-background-color: {c['accent_soft']}; selection-color: {c['ink']}; }}
    QCheckBox {{ spacing: 8px; }}
    QCheckBox::indicator {{ width: 16px; height: 16px; border-radius: 4px; border: 1px solid {c['line']};
                            background: {c['surface']}; }}
    QCheckBox::indicator:checked {{ background: {c['accent']}; border-color: {c['accent']}; image: url({g['check']}); }}
    QScrollArea {{ border: none; background: transparent; }}
    QScrollArea > QWidget > QWidget {{ background: transparent; }}
    QScrollBar:vertical {{ background: transparent; width: 10px; margin: 2px; }}
    QScrollBar::handle:vertical {{ background: {c['line']}; border-radius: 3px; min-height: 30px; }}
    QScrollBar::add-line, QScrollBar::sub-line {{ height: 0; }}
    QToolTip {{ background: {c['surface']}; color: {c['ink']}; border: 1px solid {c['line']}; }}
    QMenu {{ background: {c['surface']}; border: 1px solid {c['line']}; padding: 4px; }}
    QMenu::item {{ padding: 6px 18px; border-radius: 6px; }}
    QMenu::item:selected {{ background: {c['hover']}; }}
    """
