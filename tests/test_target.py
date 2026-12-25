from herro.target import Field, distance, is_editable, nearest

EDIT, DOC, COMBO = 50004, 50030, 50003


def test_distance():
    r = (100, 100, 200, 50)  # x 100-300, y 100-150
    assert distance(r, 150, 120) == 0
    assert distance(r, 90, 120) == 10
    assert distance(r, 150, 160) == 10
    assert distance(r, 303, 154) == 5


def test_nearest_prefers_closest_then_innermost():
    search = Field((0, 0, 400, 30))
    message = Field((0, 500, 400, 60))
    assert nearest([search, message], 200, 480) is message
    assert nearest([search, message], 200, 40) is search
    page = Field((0, 0, 1000, 1000))
    box = Field((100, 100, 300, 40))
    assert nearest([page, box], 150, 120) is box  # inside both: the smaller one
    assert nearest([], 0, 0) is None


def test_is_editable():
    rect = (0, 0, 300, 30)
    assert is_editable(EDIT, True, True, False, True, "Chrome", rect)          # chat prompt box
    assert not is_editable(DOC, True, True, True, True, "Chrome", rect)        # web page body
    assert not is_editable(EDIT, True, True, True, True, "Win32", rect)        # read-only box
    assert not is_editable(EDIT, False, True, False, True, "Win32", rect)      # not focusable
    assert not is_editable(EDIT, True, True, False, True, "Chrome", (0, 0, 0, 0))  # hidden
    assert is_editable(DOC, True, False, False, True, "Win32", rect)           # Word-style document
    assert not is_editable(DOC, True, False, False, True, "Chrome", rect)
    assert is_editable(EDIT, True, False, False, False, "Win32", rect)
    assert not is_editable(50000, True, True, False, False, "Qt", rect)       # a button with a Value
    assert is_editable(50026, True, True, False, True, "Chrome", rect)        # custom rich editor
    assert is_editable(COMBO, True, True, False, True, "Chrome", rect)        # Antigravity/web chat input
    assert is_editable(COMBO, True, True, False, False, "Win32", rect)        # editable combobox with value
    assert not is_editable(COMBO, True, True, True, False, "Win32", rect)     # read-only dropdown


def test_resolve_wakes_lazy_uia_on_empty_first_search(monkeypatch):
    import herro.target as target_mod
    from herro.target import Field, Targeter

    t = Targeter.__new__(Targeter)
    t._U = type("U", (), {"tagPOINT": lambda x, y: (x, y)})
    probed = []
    t._uia = type("UIA", (), {"ElementFromPoint": lambda self, pt: probed.append(pt)})()
    monkeypatch.setattr(target_mod, "monitor_at", lambda x, y: 1)
    monkeypatch.setattr(target_mod, "monitor_of", lambda hwnd: 1)
    monkeypatch.setattr(target_mod.user32, "GetForegroundWindow", lambda: 100)
    monkeypatch.setattr(target_mod, "root_window_at", lambda x, y: 200)
    monkeypatch.setattr(target_mod, "is_app_window", lambda hwnd: True)
    monkeypatch.setattr(target_mod, "process_name", lambda hwnd: "claude")
    monkeypatch.setattr(target_mod.time, "sleep", lambda _: None)
    t._focused = lambda: (None, ())

    calls = []
    field = Field((50, 50, 300, 40))

    def fake_find_fields(hwnd):
        calls.append(hwnd)
        return [] if len(calls) == 1 else [field]

    t._find_fields = fake_find_fields
    res = t._resolve(100, 70)
    assert calls == [200, 200]
    assert probed == [(100, 70)]
    assert res is not None and res.text_field is field


def test_paste_back_to_back_preserves_original_clipboard(monkeypatch):
    from PySide6.QtCore import QByteArray, QMimeData
    import herro.inject as inject_mod

    class FakeClipboard:
        def __init__(self, initial_text: str):
            self._md = QMimeData()
            self._md.setText(initial_text)

        def mimeData(self):
            return self._md

        def setMimeData(self, md):
            self._md = md

        def text(self):
            return self._md.text()

        def clear(self):
            self._md = QMimeData()

    cb = FakeClipboard("user-original-clip")
    timers = []
    monkeypatch.setattr(inject_mod.QGuiApplication, "clipboard", staticmethod(lambda: cb))
    monkeypatch.setattr(inject_mod, "_send_ctrl_v", lambda: None)
    monkeypatch.setattr(inject_mod.QTimer, "singleShot", staticmethod(lambda ms, fn: timers.append((ms, fn))))
    inject_mod._saved_clipboard = None
    inject_mod._paste_gen = 0

    # First dictation puts "First sentence. " on the clipboard.
    inject_mod.paste("First sentence. ", restore_clipboard=True)
    assert cb.text() == "First sentence. "
    restore_1 = [fn for ms, fn in timers if ms == 600][0]

    # Second dictation arrives 300ms later (before restore_1 has run).
    timers.clear()
    inject_mod.paste("Second sentence. ", restore_clipboard=True)
    assert cb.text() == "Second sentence. "
    restore_2 = [fn for ms, fn in timers if ms == 600][0]

    # When the first timer fires at 600ms, it is a no-op and does NOT lose the original clipboard.
    restore_1()
    assert cb.text() == "Second sentence. "

    # When the second timer fires 600ms after the second paste, the user's original clipboard is restored!
    restore_2()
    assert cb.text() == "user-original-clip"


