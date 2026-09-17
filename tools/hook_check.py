"""Verify through the real Windows hooks that shortcut keys/buttons are swallowed.

Uses F24/F23 (apps ignore them) and the mouse Back button. A backstop hook installed first
swallows any side-button event Herro lets through, so no app ever sees a Back click.
"""
import sys, time
sys.path.insert(0, ".")
from pynput import keyboard, mouse
from herro.hotkey import HotkeyListener, WM_XBUTTONDOWN, WM_XBUTTONUP

seen_keys, leaked_buttons = [], []
outer = keyboard.Listener(on_press=lambda k: seen_keys.append(("down", k)), on_release=lambda k: seen_keys.append(("up", k)))


def backstop(msg, data):
    if msg in (WM_XBUTTONDOWN, WM_XBUTTONUP):
        leaked_buttons.append(msg)
        backstop_listener.suppress_event()
    return False


backstop_listener = mouse.Listener(win32_event_filter=backstop)
for l in (outer, backstop_listener):
    l.start(); l.wait()


def run(spec, action):
    events = []
    h = HotkeyListener(spec, lambda: events.append("start"), lambda: events.append("stop"),
                       lambda q: events.append("cancel"), lambda: events.append("lock"))
    h.start(); h._listener.wait()
    if h._mouse:
        h._mouse.wait()
    time.sleep(0.3)
    action()
    time.sleep(0.3)
    h.stop()
    return events


kb, ms = keyboard.Controller(), mouse.Controller()
F24, F23 = keyboard.KeyCode.from_vk(0x87), keyboard.KeyCode.from_vk(0x86)


def keys():
    kb.press(F24); time.sleep(0.5); kb.release(F24)   # dictation shortcut: swallowed
    kb.press(F23); kb.release(F23)                     # ordinary key: passes through


def back_button():
    ms.press(mouse.Button.x1); time.sleep(0.5); ms.release(mouse.Button.x1)


ev_keys = run("135", keys)
ev_passthrough = run("135", back_button)  # side button isn't the shortcut: Herro doesn't hook the mouse
assert not ev_passthrough and len(leaked_buttons) == 2, (ev_passthrough, leaked_buttons)
leaked_buttons.clear()
ev_mouse = run("5", back_button)
# record a side button as the new shortcut
captured = []
h = HotkeyListener("135", *[lambda *a: None] * 4)
h.start(); h._listener.wait(); time.sleep(0.2)
h.capture(lambda keys, done: captured.append((keys, done)))
h._mouse.wait(); time.sleep(0.2)
ms.press(mouse.Button.x2); time.sleep(0.1); ms.release(mouse.Button.x2)
time.sleep(0.4)
mouse_hook_after = h._mouse is not None
h.stop()
backstop_listener.stop(); outer.stop()
vks = [(kind, getattr(getattr(k, "value", k), "vk", None)) for kind, k in seen_keys]
print("F24 shortcut events:", ev_keys, "| keys other hooks saw:", vks)
print("Mouse Back shortcut events:", ev_mouse, "| side-button events that got past Herro:", leaked_buttons)
assert ev_keys == ["start", "stop"] and ("down", 0x87) not in vks and ("down", 0x86) in vks
assert ev_mouse == ["start", "stop"] and not leaked_buttons
print("Recorded:", captured, "| mouse hook still installed after recording:", mouse_hook_after)
assert captured[-1] == ((0x06,), True) and not leaked_buttons and not mouse_hook_after
print("OK")
