"""Colors, icon and stylesheet."""
from __future__ import annotations

from pathlib import Path

from PySide6.QtCore import QRectF, Qt
from PySide6.QtGui import QColor, QFont, QFontDatabase, QGuiApplication, QIcon, QPainter, QPixmap

from .config import APP_DIR

LIGHT = {
    "bg": "#FCFCFB", "side": "#F5F4F0", "surface": "#FFFFFF", "ink": "#1A1A1A", "muted": "#71716E",
    "line": "#EEEBE3", "accent": "#1A1A1A", "accent_ink": "#FCFCFB", "accent_soft": "#F0D7FF",
    "accent_text": "#1A1A1A", "hover": "#EEEBE3", "danger": "#EE6A6A",
    "secondary": "#EEEBE3", "tertiary": "#F5F4F0", "secondary_text": "#1A1A1A",
    "lavender": "#F0D7FF", "yellow": "#FFFFEB", "teal": "#034F46",
}
DARK = {
    "bg": "#1A1A1A", "side": "#202020", "surface": "#000000", "ink": "#E9E8E1", "muted": "#9D9C98",
    "line": "#30302F", "accent": "#FCFCFB", "accent_ink": "#1A1A1A", "accent_soft": "#F0D7FF",
    "accent_text": "#1A1A1A", "hover": "#30302F", "danger": "#FF5757",
    "secondary": "#30302F", "tertiary": "#202020", "secondary_text": "#DEDDD7",
    "lavender": "#F0D7FF", "yellow": "#FFFFEB", "teal": "#034F46",
}
FONT_FAMILY = "Figtree"
_fonts_registered = False
_appearance = "system"


def register_fonts() -> None:
    """Use the bundled OFL font in every existing Qt entry point."""
    global _fonts_registered
    app = QGuiApplication.instance()
    if _fonts_registered or app is None:
        return
    for font_path in sorted((Path(__file__).resolve().parents[1] / "icons" / "fonts").glob("*.ttf")):
        QFontDatabase.addApplicationFont(str(font_path))
    font = QFont(app.font())
    font.setFamilies([FONT_FAMILY, "Segoe UI"])
    font.setPixelSize(15)
    font.setWeight(QFont.Weight.Normal)
    if hasattr(font, "setFeature"):
        font.setFeature(QFont.Tag.fromString("salt"), 1)
    app.setFont(font)
    _fonts_registered = True


def palette() -> dict:
    if _appearance == "light":
        return LIGHT
    if _appearance == "dark":
        return DARK
    hints = QGuiApplication.styleHints()
    return DARK if hints.colorScheme() == Qt.ColorScheme.Dark else LIGHT


def apply_appearance(mode=None) -> None:
    """Apply a saved preference; Windows changes affect System mode only."""
    global _appearance
    if mode is not None:
        _appearance = mode if mode in ("system", "light", "dark") else "system"
    app = QGuiApplication.instance()
    if app is not None:
        if mode is not None and hasattr(app.styleHints(), 'setColorScheme'):
            hints = app.styleHints()
            if _appearance == 'system':
                hints.unsetColorScheme()
            else:
                hints.setColorScheme(Qt.ColorScheme.Dark if _appearance == 'dark'
                                     else Qt.ColorScheme.Light)
        css = stylesheet(palette())
        if app.styleSheet() != css:
            app.setStyleSheet(css)


def navigation_icon(name: str, colors: dict | None = None) -> QIcon:
    """Small original outline marks for Herro's existing navigation pages."""
    paths = {
        "Sun": '<circle cx="10" cy="10" r="3"/><path d="M10 1v2m0 14v2M1 10h2m14 0h2M3.6 3.6 5 5m10 10 1.4 1.4M3.6 16.4 5 15M15 5l1.4-1.4"/>',
        "Moon": '<path d="M16.5 12A7 7 0 0 1 8 3.5 7 7 0 1 0 16.5 12Z"/>',
        "Home": '<path d="m3 9 7-6 7 6v8H5V9m3 8v-5h4v5"/>',
        "Dictionary": '<path d="M10 5c-3-2-5-2-7-1v12c2-1 4-1 7 1m0-12c3-2 5-2 7-1v12c-2-1-4-1-7 1V5"/>',
        "Settings": '<circle cx="10" cy="10" r="3"/><path d="m8 3 .5-1h3l.5 1 2 .8 1.2-.2 1.5 2.6-.7 1.1.2 2.2.8 1v3l-1 .5-.8 2-1.1.6-1.5-.3-2 .7h-3l-.5-1-2-.8-1.2.2L2.9 12l.7-1.1-.2-2.2-.8-1 1.5-2.6 1.1.1L8 3Z"/>',
        "Writing": '<path d="m4 13-1 4 4-1L17 6l-3-3L4 13Zm8-8 3 3M5 12l3 3"/>',
        "Snippets": '<rect x="6" y="3" width="11" height="12" rx="2"/><path d="M13 17H5a2 2 0 0 1-2-2V7m6 0h5m-5 3h5"/>',
        "Scratchpad": '<rect x="3" y="3" width="14" height="14" rx="2"/><path d="M6 7h8M6 10h8m-8 3h5"/>',
        "Accuracy": '<path d="M3 3v14h14M6 13l3-4 3 2 4-6"/>',
    }
    color = (colors or palette())["ink"]
    svg = (f'<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40" viewBox="0 0 20 20" '
           f'fill="none" stroke="{color}" stroke-width="1.5" stroke-linecap="round" '
           f'stroke-linejoin="round">{paths.get(name, "")}</svg>')
    pixmap = QPixmap()
    pixmap.loadFromData(svg.encode(), "SVG")
    pixmap.setDevicePixelRatio(2)
    return QIcon(pixmap)


def icon_pixmap(size: int, accent: str = "#F0D7FF", mark: str = "#1A1A1A") -> QPixmap:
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
        "up": f'<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12" viewBox="0 0 12 12">'
        f'<path d="M3 7.5 6 4.5 9 7.5" fill="none" stroke="{c["muted"]}" stroke-width="1.6" '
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
    register_fonts()
    g = _glyphs(c)
    return f"""
    QWidget {{ color: {c['ink']}; }}
    QMainWindow, QDialog, QMessageBox, #Page {{ background: {c['bg']}; }}
    #MainSurface {{ background: {c['side']}; }}
    #ContentPanel {{ background: {c['bg']}; border: 1px solid {c['line']};
                     border-top-left-radius: 24px; border-top-right-radius: 24px;
                     border-bottom-left-radius: 16px; border-bottom-right-radius: 16px; }}
    #ContentPanel #Page {{ background: transparent; }}
    QLabel {{ background: transparent; }}
    #Sidebar {{ background: {c['side']}; border-right: 1px solid {c['line']};
                border-top-left-radius: 12px; border-bottom-left-radius: 12px; }}
    #Wordmark {{ font-size: 24px; font-weight: 600; }}
    #Status {{ color: {c['muted']}; font-size: 12px; padding: 12px 8px; }}
    #NavButton {{ text-align: left; padding: 8px; border: none; border-radius: 6px;
                   background: transparent; font-size: 15px; font-weight: 550; }}
    #NavButton:hover {{ background: {c['hover']}; }}
    #NavButton:checked {{ background: {c['secondary']}; }}
    #ThemeToggle {{ padding: 6px; border: 1px solid transparent; border-radius: 6px; background: transparent; }}
    #ThemeToggle:hover {{ background: {c['hover']}; }}
    #ThemeToggle:focus {{ border-color: {c['ink']}; }}
    #H1 {{ font-size: 24px; font-weight: 600; }}
    #H2 {{ font-size: 18px; font-weight: 550; }}
    #Muted {{ color: {c['muted']}; }}
    #DayHeader {{ color: {c['muted']}; font-size: 12px; font-weight: 550; padding: 16px 0 4px 0; }}
    #Card {{ background: {c['surface']}; border: 1px solid {c['line']}; border-radius: 12px; }}
    #HistoryList {{ background: {c['bg']}; border: 1px solid {c['line']}; border-radius: 16px; }}
    #Card[historyRow="true"] {{ background: transparent; border: none;
                               border-bottom: 1px solid {c['line']}; border-radius: 0; }}
    #Card[historyRow="true"]:hover {{ background: {c['tertiary']}; }}
    #Hint {{ background: {c['tertiary']}; border: 1px solid {c['line']}; border-radius: 12px; }}
    #StatsPanel {{ background: {c['tertiary']}; border: 1px solid {c['line']}; border-radius: 16px; }}
    #StatValue {{ font-family: 'EB Garamond', '{FONT_FAMILY}'; font-size: 28px; font-weight: 400; }}
    #StatLabel {{ color: {c['muted']}; font-size: 16px; font-weight: 400; }}
    #Kbd {{ background: {c['surface']}; border: 1px solid {c['line']};
            border-radius: 4px; padding: 3px 8px; font-size: 12px; font-weight: 550; }}
    #Chip {{ background: {c['accent_soft']}; color: {c['accent_text']}; border-radius: 8px; padding: 1px 7px;
             font-size: 12px; font-weight: 550; }}
    #Meta {{ color: {c['muted']}; font-size: 12px; }}
    #Body {{ font-size: 15px; }}
    QPushButton {{ background: {c['surface']}; border: 1px solid {c['line']}; border-radius: 8px;
                   padding: 8px 16px; min-height: 18px; font-weight: 550; }}
    QPushButton:hover {{ background: {c['hover']}; }}
    QPushButton:pressed {{ background: {c['secondary']}; }}
    QPushButton:disabled {{ color: {c['muted']}; background: {c['tertiary']}; }}
    QPushButton:focus-visible {{ border-color: {c['ink']}; }}
    QPushButton#Primary, QDialogButtonBox QPushButton:default {{ background: {c['accent']};
                        color: {c['accent_ink']}; border: 1px solid {c['accent']}; font-weight: 550; }}
    QPushButton#Primary:hover {{ background: {c['accent']}; }}
    QPushButton#Ghost {{ background: transparent; border: none; color: {c['muted']};
                        padding: 6px 12px; min-height: 20px; font-size: 12px; font-weight: 550; }}
    QPushButton#Ghost:hover {{ color: {c['ink']}; background: {c['hover']}; }}
    QPushButton#Danger {{ color: {c['danger']}; }}
    QLineEdit, QComboBox, QPlainTextEdit, QAbstractSpinBox {{ background: {c['surface']}; color: {c['ink']};
                           border: 1px solid {c['line']}; border-radius: 8px;
                           padding: 8px 12px; selection-background-color: {c['lavender']};
                           selection-color: #1A1A1A; }}
    QLineEdit:focus, QComboBox:focus, QPlainTextEdit:focus {{ border-color: {c['ink']}; }}
    QLineEdit:disabled, QComboBox:disabled {{ color: {c['muted']}; background: {c['tertiary']}; }}
    QComboBox::drop-down {{ border: none; width: 28px; }}
    QComboBox::down-arrow {{ image: url({g['chevron']}); width: 12px; height: 12px; }}
    QSpinBox::up-button, QDoubleSpinBox::up-button {{ width: 20px; border: none; background: transparent; }}
    QSpinBox::down-button, QDoubleSpinBox::down-button {{ width: 20px; border: none; background: transparent; }}
    QSpinBox::up-arrow, QDoubleSpinBox::up-arrow {{ image: url({g['up']}); width: 10px; height: 10px; }}
    QSpinBox::down-arrow, QDoubleSpinBox::down-arrow {{ image: url({g['chevron']}); width: 10px; height: 10px; }}
    QComboBox QAbstractItemView {{ background: {c['surface']}; border: 1px solid {c['line']};
                                   selection-background-color: {c['secondary']}; selection-color: {c['ink']};
                                   padding: 4px; outline: none; }}
    QCheckBox {{ spacing: 8px; }}
    QCheckBox::indicator {{ width: 16px; height: 16px; border-radius: 4px; border: 1px solid {c['muted']};
                            background: {c['surface']}; }}
    QCheckBox::indicator:checked {{ background: {c['accent']}; border-color: {c['accent']}; image: url({g['check']}); }}
    QScrollArea {{ border: none; background: transparent; }}
    QScrollArea > QWidget > QWidget {{ background: transparent; }}
    QScrollBar:vertical {{ background: transparent; width: 10px; margin: 2px; }}
    QScrollBar::handle:vertical {{ background: {c['secondary']}; border-radius: 3px; min-height: 30px; }}
    QScrollBar::handle:vertical:hover {{ background: {c['muted']}; }}
    QScrollBar::add-line, QScrollBar::sub-line {{ height: 0; }}
    QScrollBar::add-page, QScrollBar::sub-page {{ background: transparent; }}
    QTableView, QListView {{ background: {c['surface']}; alternate-background-color: {c['tertiary']};
                            border: 1px solid {c['line']}; border-radius: 8px; gridline-color: {c['line']};
                            selection-background-color: {c['lavender']}; selection-color: #1A1A1A; }}
    QHeaderView::section {{ background: {c['tertiary']}; color: {c['muted']}; border: none;
                           border-bottom: 1px solid {c['line']}; padding: 8px 12px; font-size: 12px; font-weight: 550; }}
    QToolTip {{ background: {c['surface']}; color: {c['ink']}; border: 1px solid {c['line']};
                border-radius: 6px; padding: 6px 8px; font-size: 12px; }}
    QMenu {{ background: {c['surface']}; border: 1px solid {c['line']}; border-radius: 8px; padding: 4px; }}
    QMenu::item {{ padding: 8px 12px; border-radius: 4px; }}
    QMenu::item:selected {{ background: {c['secondary']}; }}
    QMenu::separator {{ height: 1px; background: {c['line']}; margin: 4px 8px; }}
    """
