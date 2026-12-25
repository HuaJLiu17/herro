import pytest

from herro import hotkey as hk
from herro.hotkey import CTRL, Hotkey, HotkeyListener

DOWN, UP = 0x100, 0x101
RCTRL, LCTRL, RALT, SPACE, CAPS, A, ESC, F9 = 0xA3, 0xA2, 0xA5, 0x20, 0x14, 0x41, 0x1B, 0x78


@pytest.fixture(autouse=True)
def no_os(monkeypatch):
    monkeypatch.setattr(hk, "_physically_down", lambda vk: True)
    monkeypatch.setattr(hk, "_tap_dummy", lambda: None)


class Clock:
    def __init__(self, monkeypatch):
        self.t = 1000.0
        monkeypatch.setattr(hk.time, "monotonic", lambda: self.t)

    def wait(self, s):
        self.t += s


@pytest.fixture
def clock(monkeypatch):
    return Clock(monkeypatch)


def listener(spec):
    events = []
    lst = HotkeyListener(spec, lambda: events.append("start"), lambda: events.append("stop"),
                         lambda q: events.append(f"cancel{'' if q else '!'}"), lambda: events.append("lock"))
    return lst, events


def test_parse_and_legacy():
    assert Hotkey.parse("right_ctrl") == Hotkey((RCTRL,))
    assert Hotkey.parse("17+91").label == "Ctrl + Win"
    assert Hotkey.parse("20").label == "Caps Lock"
    with pytest.raises(ValueError):
        Hotkey.parse("")


def test_matches_exactly():
    combo = Hotkey((CTRL, SPACE))
    assert combo.matches({LCTRL, SPACE}) and combo.matches({RCTRL, SPACE})
    assert not combo.matches({LCTRL})
    assert not combo.matches({LCTRL, 0xA0, SPACE})  # extra Shift
    assert not Hotkey((RCTRL,)).matches({LCTRL})


@pytest.mark.parametrize("pressed, expected, error", [
    ((RCTRL,), "163", ""),
    ((LCTRL, 0x5B), "17+91", ""),
    ((0x5B, LCTRL), "17+91", ""),  # order-independent
    ((RCTRL, 0xA0, SPACE), "17+16+32", ""),
    ((CAPS,), "20", ""),
    ((F9,), "120", ""),
    ((LCTRL, RCTRL), "17", ""),
    ((A,), None, "typing"),
    ((SPACE,), None, "typing"),
    ((0xA0, A), None, "types a character"),
    ((LCTRL, A, SPACE), None, "one other key"),
    ((ESC,), None, ""),
    ((LCTRL, ESC), None, "reserved"),
    ((), None, ""),
])
def test_from_capture(pressed, expected, error):
    got, msg = Hotkey.from_capture(pressed)
    assert (str(got) if got else None) == expected
    assert error in msg if error else msg == ""


def test_hold_single_key(clock):
    lst, ev = listener("163")
    assert lst.handle(DOWN, RCTRL) is False  # modifiers are never swallowed
    clock.wait(1)
    lst.handle(UP, RCTRL)
    assert ev == ["start", "stop"]


def test_combo_swallows_trigger_key(clock):
    lst, ev = listener("17+32")
    assert lst.handle(DOWN, LCTRL) is False
    assert ev == []
    assert lst.handle(DOWN, SPACE) is True
    assert lst.handle(DOWN, SPACE) is True  # auto-repeat stays hidden
    assert lst.is_down
    clock.wait(1)
    assert lst.handle(UP, SPACE) is True
    assert lst.handle(UP, LCTRL) is False
    assert ev == ["start", "stop"]
    # Ctrl+Space pressed with Shift also held is a different shortcut
    lst.handle(DOWN, 0xA0); lst.handle(DOWN, LCTRL)
    assert lst.handle(DOWN, SPACE) is False
    assert ev == ["start", "stop"]


def test_single_key_is_swallowed(clock):
    lst, ev = listener("20")
    assert lst.handle(DOWN, CAPS) is True
    clock.wait(1)
    assert lst.handle(UP, CAPS) is True
    assert ev == ["start", "stop"]


def test_other_key_cancels(clock):
    lst, ev = listener("163")
    lst.handle(DOWN, RCTRL)
    lst.handle(DOWN, 0x43)  # Right Ctrl + C
    clock.wait(1)
    lst.handle(UP, 0x43); lst.handle(UP, RCTRL)
    assert ev == ["start", "cancel"]


def test_double_tap_hands_free(clock):
    lst, ev = listener("17+91")
    for _ in range(2):
        lst.handle(DOWN, LCTRL); lst.handle(DOWN, 0x5B)
        clock.wait(0.08)
        lst.handle(UP, 0x5B); lst.handle(UP, LCTRL)
        clock.wait(0.1)
    assert ev == ["start", "cancel", "start", "lock"]
    lst.handle(DOWN, A); lst.handle(UP, A)  # typing while hands-free is fine
    clock.wait(3)
    lst.handle(DOWN, LCTRL); lst.handle(DOWN, 0x5B)
    lst.handle(UP, LCTRL)
    assert lst.is_down
    lst.handle(UP, 0x5B)
    assert ev == ["start", "cancel", "start", "lock", "stop"]
    assert not lst.is_down


def test_escape_cancels(clock):
    lst, ev = listener("120")
    lst.handle(DOWN, F9)
    lst.handle(DOWN, ESC)
    assert ev == ["start", "cancel!"]


def test_altgr_fake_ctrl_ignored(clock):
    lst, ev = listener("165")
    lst.handle(DOWN, LCTRL, 0x21D)
    lst.handle(DOWN, RALT)
    clock.wait(1)
    lst.handle(UP, LCTRL, 0x21D)
    lst.handle(UP, RALT)
    assert ev == ["start", "stop"]


def test_capture_records_and_swallows(clock):
    lst, ev = listener("163")
    seen = []
    lst.capture(lambda keys, done: seen.append((keys, done)))
    assert lst.handle(DOWN, LCTRL) is True
    assert lst.handle(DOWN, 0x5B) is True
    assert lst.handle(UP, LCTRL) is True
    assert lst.handle(UP, 0x5B) is True
    assert seen[-1] == ((LCTRL, 0x5B), True)
    assert ev == []  # nothing dictated while recording a shortcut
    # releases of keys that were down before capture started still reach Windows
    lst.handle(DOWN, A)
    lst.capture(lambda keys, done: None)
    assert lst.handle(UP, A) is False


def test_paused(clock):
    lst, ev = listener("163")
    lst.enabled = False
    lst.handle(DOWN, RCTRL); clock.wait(1); lst.handle(UP, RCTRL)
    assert ev == []


def test_mouse_side_button(clock):
    lst, ev = listener("5")
    assert Hotkey.parse("5").label == "Mouse Back"
    assert lst.handle(DOWN, 0x05) is True  # swallowed, so the browser doesn't go Back
    clock.wait(1)
    assert lst.handle(UP, 0x05) is True
    assert ev == ["start", "stop"]
    # the other side button is just another key: it cancels a hold
    lst.handle(DOWN, 0x05); lst.handle(DOWN, 0x06)
    assert ev == ["start", "stop", "start", "cancel"]


def test_mouse_button_double_tap(clock):
    lst, ev = listener("6")
    for _ in range(2):
        lst.handle(DOWN, 0x06); clock.wait(0.08); lst.handle(UP, 0x06); clock.wait(0.1)
    lst.handle(DOWN, 0x41); lst.handle(UP, 0x41)
    clock.wait(2)
    lst.handle(DOWN, 0x06); lst.handle(UP, 0x06)
    assert ev == ["start", "cancel", "start", "lock", "stop"]


def test_mouse_capture_and_combo(clock):
    assert str(Hotkey.from_capture((0x06,))[0]) == "6"
    combo, _ = Hotkey.from_capture((LCTRL, 0x05))
    assert combo.label == "Ctrl + Mouse Back"
    assert Hotkey.from_capture((0x05, 0x06))[0] is None
    lst, ev = listener(str(combo))
    lst.handle(DOWN, LCTRL)
    assert lst.handle(DOWN, 0x05) is True
    clock.wait(1)
    lst.handle(UP, 0x05)
    assert ev == ["start", "stop"]


def test_host_listener_tracks_events_and_held(clock, monkeypatch):
    from herro.hotkey_host import HostListener, heal_stuck_modifiers

    held = []
    lst = HostListener("17+32", *[lambda *a: None] * 4, on_held=held.append)
    lst.handle(DOWN, LCTRL)
    lst.handle(DOWN, SPACE)
    lst.handle(UP, SPACE)
    lst.handle(UP, LCTRL)
    assert held == [True, False]
    assert lst.last_event[LCTRL][0] is False

    # Windows still reports Left Ctrl down 2 s after we saw it released: release it once.
    sent = []
    monkeypatch.setattr("herro.hotkey_host._physically_down", lambda vk: vk == LCTRL)
    monkeypatch.setattr("herro.hotkey_host.time.monotonic", lambda: clock.t)

    class FakeUser32:
        def keybd_event(self, *args):
            sent.append(args)

        def MapVirtualKeyW(self, vk, kind):
            return 0x1D

    monkeypatch.setattr("herro.hotkey_host.ctypes.windll", type("W", (), {"user32": FakeUser32()})())
    healed = {}
    clock.wait(0.5)
    assert heal_stuck_modifiers(lst, healed) == []  # too soon to judge
    clock.wait(1.5)
    assert heal_stuck_modifiers(lst, healed) == [LCTRL]
    assert sent == [(LCTRL, 0x1D, 0x2, 0)]
    assert heal_stuck_modifiers(lst, healed) == []  # rate-limited


def test_no_heal_while_key_is_held(clock, monkeypatch):
    from herro.hotkey_host import HostListener, heal_stuck_modifiers

    lst = HostListener("163", *[lambda *a: None] * 4, on_held=lambda h: None)
    monkeypatch.setattr("herro.hotkey_host._physically_down", lambda vk: True)
    monkeypatch.setattr("herro.hotkey_host.time.monotonic", lambda: clock.t)
    lst.handle(DOWN, 0x5B)  # Win held (last event is a press)
    clock.wait(5)
    assert heal_stuck_modifiers(lst, {}) == []


def test_hotkey_client_cancels_active_recording_and_backs_off_on_crash(clock, monkeypatch):
    from herro.hotkey_host import HotkeyClient

    events = []
    statuses = []
    sleeps = []
    monkeypatch.setattr("herro.hotkey_host.time.monotonic", lambda: clock.t)
    monkeypatch.setattr("herro.hotkey_host.time.sleep", lambda d: sleeps.append(d))

    client = HotkeyClient(
        "163",
        lambda: events.append("start"),
        lambda: events.append("stop"),
        lambda q: events.append(f"cancel:{q}"),
        lambda: events.append("lock"),
        on_status=statuses.append,
    )
    monkeypatch.setattr(client, "_spawn", lambda: events.append("spawn"))

    class FakeProc:
        def __init__(self, lines):
            self.stdout = lines
            self.returncode = 1

        def wait(self):
            return 1

    # 1. Crash mid-recording -> cancels recording and respawns with 1s delay.
    proc1 = FakeProc(['{"ev": "start"}\n'])
    client._proc = proc1
    client._read(proc1)
    assert events == ["start", "cancel:True", "spawn"]
    assert sleeps == [1]

    # 2. Five more crashes while idle -> no spurious cancel, exponential backoff, then status after MAX_RESTARTS.
    events.clear()
    for _ in range(5):
        proc = FakeProc([])
        client._proc = proc
        client._read(proc)
    assert "cancel:True" not in events
    assert sleeps == [1, 2, 4, 8, 16]
    assert statuses == ["Hotkey helper stopped — restart Herro"]

