"""Live check of context fitting: select a word mid-sentence, 're-dictate' it, read the field back.

Uses a Qt window and an isolated Microsoft Edge app window (temporary profile). Keys are only sent
while the test window is in front; the previously active window gets focus back at the end.
"""
import os, subprocess, sys, tempfile, time
if "--unattended" not in sys.argv:
    sys.exit("This test types into windows. Run it only while nobody is using the PC: add --unattended.")
os.environ["QT_ENABLE_HIGHDPI_SCALING"] = "0"
sys.path.insert(0, ".")
from PySide6.QtWidgets import QApplication, QLineEdit, QTextEdit, QWidget
from herro import inject
from herro.target import EnumWindowsProc, Targeter, process_name, user32


def find_window(title):
    found = []

    def visit(h, _):
        n = user32.GetWindowTextLengthW(h)
        if n:
            import ctypes
            buf = ctypes.create_unicode_buffer(n + 1)
            ctypes.windll.user32.GetWindowTextW(h, buf, n + 1)
            if buf.value.startswith(title) and user32.IsWindowVisible(h):
                found.append(h)
        return True

    user32.EnumWindows(EnumWindowsProc(visit), 0)
    return found[0] if found else 0

app = QApplication(sys.argv)
prev_fg = user32.GetForegroundWindow()
t = Targeter()
results = []


def pump(seconds):
    end = time.time() + seconds
    while time.time() < end:
        app.processEvents(); time.sleep(0.01)


def wait(fut, limit=5):
    end = time.time() + limit
    while not fut.done() and time.time() < end:
        app.processEvents(); time.sleep(0.01)
    return fut.result(timeout=0)


def front(hwnd):
    user32.keybd_event(0xE8, 0, 0, None); user32.keybd_event(0xE8, 0, 2, None)
    user32.SetForegroundWindow(hwnd); pump(0.3)
    return user32.GetForegroundWindow() == hwnd


def dictate(label, spoken, expect_paste, window, read_back, expect_final):
    fitted = wait(t.prepare(spoken, True, set()))
    results.append((f"{label}: fitted", expect_paste, fitted))
    if user32.GetForegroundWindow() != window:
        results.append((f"{label}: pasted", "test window in front", "skipped, focus moved"))
        return
    inject.paste(fitted, restore_clipboard=True); pump(0.8)
    results.append((f"{label}: result", expect_final, read_back()))


# --- Qt ---------------------------------------------------------------------------------
w = QWidget(); w.setWindowTitle("Herro context test"); w.resize(700, 200); w.move(100, 100)
line = QLineEdit(w); line.setGeometry(20, 20, 660, 30)
box = QTextEdit(w); box.setGeometry(20, 70, 660, 110)
w.show(); pump(0.3)
if front(int(w.winId())):
    line.setText("if I mess up I have to change XXXX by hand.")
    line.setFocus(); line.setSelection(line.text().index("XXXX"), 4); pump(0.2)
    dictate("Qt line, replace selection", "Some words.", "some words", int(w.winId()), line.text,
            "if I mess up I have to change some words by hand.")
    box.setPlainText("it has no memory of the most recent sentence")
    box.setFocus(); box.moveCursor(box.textCursor().MoveOperation.End); pump(0.2)
    dictate("Qt box, continue sentence", "Or dictation.", " or dictation. ", int(w.winId()), box.toPlainText,
            "it has no memory of the most recent sentence or dictation. ")
w.close(); pump(0.2)

# --- Edge (Chromium) --------------------------------------------------------------------
edge = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"
if os.path.exists(edge):
    tmp = tempfile.mkdtemp(prefix="herro-edge-")
    page = os.path.join(tmp, "page.html")
    with open(page, "w", encoding="utf-8") as f:
        f.write("""<!doctype html><title>Herro context test</title>
<textarea id=t style="width:90%;height:120px">then use the dictation from XXXX. It works.</textarea>
<script>const t=document.getElementById('t');t.focus();const i=t.value.indexOf('XXXX');t.setSelectionRange(i,i+4);
document.title='Herro context test';</script>""")
    proc = subprocess.Popen([edge, f"--user-data-dir={tmp}", "--no-first-run", "--no-default-browser-check",
                             "--disable-sync", "--disable-features=msEdgeSyncConsentDialog,msImplicitSignin",
                             "--force-renderer-accessibility", f"--app=file:///{page}", "--window-size=800,300"])
    hwnd = 0
    for _ in range(100):
        pump(0.1)
        hwnd = find_window("Herro context test")
        if hwnd:
            break
    if hwnd and front(hwnd):
        pump(1.0)

        def value():
            def read():
                el, _ = t._focused()
                return el.GetCurrentPropertyValue(t._U.UIA_ValueValuePropertyId)
            return wait(t._submit(read))

        dictate("Edge textarea, before a period", "Herro.", "Herro", hwnd, value,
                "then use the dictation from Herro. It works.")
    else:
        results.append(("Edge window", "in front", "not found or not in front"))
    subprocess.run(["taskkill", "/F", "/T", "/PID", str(proc.pid)], capture_output=True)

if prev_fg:
    front(prev_fg)
ok = True
for label, want, got in results:
    passed = want == got
    ok &= passed
    print(f"{'PASS' if passed else 'FAIL'}  {label}: expected {want!r}, got {got!r}")
print("OK" if ok else "PROBLEMS")
