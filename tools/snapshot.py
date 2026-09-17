"""Render the main window pages and HUD states to PNGs for visual checks."""
import sys, time
from pathlib import Path
from PySide6.QtWidgets import QApplication, QStyleFactory
from PySide6.QtCore import QTimer, Qt

out = Path(sys.argv[1]); out.mkdir(parents=True, exist_ok=True)
dark = "--dark" in sys.argv
qapp = QApplication(sys.argv)
qapp.styleHints().setColorScheme(Qt.ColorScheme.Dark if dark else Qt.ColorScheme.Light)
from herro.app import HerroApp
from herro.theme import palette, stylesheet
qapp.setStyle(QStyleFactory.create("Fusion")); qapp.setStyleSheet(stylesheet(palette()))
h = HerroApp(qapp)
s = h.store
if not s.history():
    s.add_history("Um, so I tested harrow with cloud code today.", "So I tested Herro with Claude Code today.", 3.4, 0.09, "notepad")
    s.add_history("Reply to Sam: sounds good, see you at three.", "Reply to Sam: sounds good, see you at three.", 2.9, 0.07, "chrome")
h.show_window()
tag = "dark" if dark else "light"
def shoot():
    for i, name in enumerate(["home", "dictionary", "settings"]):
        h.window.show_page(i); qapp.processEvents()
        h.window.grab().save(str(out / f"{tag}-{name}.png"))
    # shortcut recorder states (keyboard capture stubbed so real typing isn't swallowed)
    h.hotkey.capture = lambda cb: None
    rec = h.window.settings.shortcut
    rec.toggle(); qapp.processEvents()
    h.window.grab().save(str(out / f"{tag}-settings-recording.png"))
    rec._on_keys((0xA2, 0x5B), False); qapp.processEvents()
    h.window.grab().save(str(out / f"{tag}-settings-pressing.png"))
    rec._on_keys((0x41,), True); qapp.processEvents()
    h.window.grab().save(str(out / f"{tag}-settings-error.png"))
    h.hotkey._sync_mouse = lambda: None  # don't install a real mouse hook for a screenshot
    rec.toggle(); rec._on_keys((0xA2, 0x05), True); qapp.processEvents()
    h.window.resize(840, 560); qapp.processEvents()
    h.window.grab().save(str(out / f"{tag}-settings-mouse-narrow.png"))
    h.window.resize(980, 700)
    h.recorder.level = 0.05
    h.hud.listening(); 
    for _ in range(40):
        h.recorder.level = 0.01 + 0.08 * (_ % 7) / 7; h.hud._tick()
    h.hud.grab().save(str(out / f"{tag}-hud-listening.png"))
    h.hud.working(); h.hud._phase = 0.3; h.hud.grab().save(str(out / f"{tag}-hud-working.png"))
    h.hud.message("Didn't catch that"); h.hud.grab().save(str(out / f"{tag}-hud-message.png"))
    h.quit()
QTimer.singleShot(500, shoot)
qapp.exec()
