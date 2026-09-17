"""Real check of text-field targeting against a test window (two fields + a text box).

It briefly takes focus. Keys are only sent while the test window is in front,
and focus is returned to the previously active window at the end.
"""
import ctypes, os, sys, time
if "--unattended" not in sys.argv:
    sys.exit("This test types into windows. Run it only while nobody is using the PC: add --unattended.")
os.environ["QT_ENABLE_HIGHDPI_SCALING"] = "0"  # widget coordinates == screen pixels
sys.path.insert(0, ".")
from PySide6.QtCore import QTimer
from PySide6.QtWidgets import QApplication, QLineEdit, QPushButton, QTextEdit, QWidget
from herro import inject
from herro.target import Targeter, cursor_pos, user32

import logging; logging.basicConfig(level=logging.WARNING, format="%(name)s: %(message)s"); logging.getLogger("herro.target").setLevel(logging.DEBUG)
app = QApplication(sys.argv)
prev_fg = user32.GetForegroundWindow()
w = QWidget(); w.setWindowTitle("Herro targeting test"); w.resize(700, 400)
cx, cy = cursor_pos()
screen = app.screenAt(app.primaryScreen().geometry().center())
for s in app.screens():
    if s.geometry().contains(cx, cy):
        screen = s
g = screen.availableGeometry()
w.move(g.x() + 60, g.y() + 60)
a = QLineEdit(w); a.setGeometry(20, 20, 300, 30); a.setAccessibleName("field a")
b = QLineEdit(w); b.setGeometry(380, 20, 300, 30); b.setAccessibleName("field b")
c = QTextEdit(w); c.setGeometry(20, 200, 660, 150); c.setPlainText("existing text. "); c.setAccessibleName("box c")
btn = QPushButton("idle", w); btn.setGeometry(20, 100, 100, 30)
w.show(); w.raise_(); w.activateWindow()
t = Targeter()
results = []


def g2s(widget, x, y):
    p = widget.mapToGlobal(widget.rect().topLeft())
    return p.x() + x, p.y() + y


def name_of(target):
    if target is None or target.text_field is None:
        return target and target.reason
    r = target.text_field.rect
    for wid, n in ((a, "a"), (b, "b"), (c, "c")):
        x, y = g2s(wid, 0, 0)
        if abs(r[0] - x) <= 3 and abs(r[1] - y) <= 3:
            return n
    return f"other {r}"


def wait(fut):
    while not fut.done():
        app.processEvents(); time.sleep(0.01)
    return fut.result()


def run():
    user32.keybd_event(0xE8, 0, 0, None); user32.keybd_event(0xE8, 0, 2, None)
    user32.SetForegroundWindow(int(w.winId())); time.sleep(0.3); app.processEvents()
    btn.setFocus(); app.processEvents(); time.sleep(0.2)
    mine = int(w.winId())
    assert user32.GetForegroundWindow() == mine, "test window did not come to the front"

    checks = [("pointer right of field b", g2s(w, 690, 60), "b"),
              ("pointer inside box c", g2s(w, 100, 300), "c"),
              ("pointer just below field a", g2s(w, 60, 90), "a")]
    for label, (x, y), want in checks:
        got = name_of(wait(t.resolve(x, y)))
        results.append((label, want, got))

    # Herro focuses box c itself, moves the caret to the end, and pastes.
    target = wait(t.resolve(*g2s(w, 100, 300)))
    moved = wait(t.activate(target)); app.processEvents()
    results.append(("focus moved into box c", "field / c", f"{moved} / {'c' if app.focusWidget() is c else app.focusWidget()}"))
    if user32.GetForegroundWindow() == mine and app.focusWidget() is c:
        c.moveCursor(c.textCursor().MoveOperation.Start)  # simulate a caret elsewhere
        inject.paste("dictated", restore_clipboard=True, caret_to_end=moved == "field")
        for _ in range(40):
            app.processEvents(); time.sleep(0.02)
        results.append(("text appended to box c", "existing text. dictated", c.toPlainText()))

    # Typing in field a already: that wins, even with the pointer over box c.
    a.setFocus(); app.processEvents(); time.sleep(0.15)
    target = wait(t.resolve(*g2s(w, 100, 300)))
    results.append(("focused field wins", "focused field", target.reason if target else None))

    # Clicking into field b while talking wins over the pointer target.
    btn.setFocus(); app.processEvents(); time.sleep(0.15)
    target = wait(t.resolve(*g2s(w, 100, 300)))
    b.setFocus(); app.processEvents(); time.sleep(0.15)
    moved = wait(t.activate(target)); app.processEvents()
    results.append(("focus changed while talking", "'' / b", f"{moved!r} / {'b' if app.focusWidget() is b else app.focusWidget()}"))

    w.close()
    if prev_fg:
        user32.keybd_event(0xE8, 0, 0, None); user32.keybd_event(0xE8, 0, 2, None)
        user32.SetForegroundWindow(prev_fg)
    app.quit()


QTimer.singleShot(400, run)
app.exec()
ok = True
for label, want, got in results:
    passed = str(want) == str(got)
    ok &= passed
    print(f"{'PASS' if passed else 'FAIL'}  {label}: expected {want!r}, got {got!r}")
print("OK" if ok and len(results) == 7 else "PROBLEMS")
