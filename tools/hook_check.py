"""Verify through the real Windows hook that the shortcut key is swallowed. Uses F24/F23, which apps ignore."""
import sys, time
sys.path.insert(0, ".")
from pynput import keyboard
from herro.hotkey import HotkeyListener

seen = []
outer = keyboard.Listener(on_press=lambda k: seen.append(("down", k)), on_release=lambda k: seen.append(("up", k)))
outer.start(); outer.wait()
events = []
herro = HotkeyListener("135", lambda: events.append("start"), lambda: events.append("stop"),
                       lambda q: events.append("cancel"), lambda: events.append("lock"))
herro.start(); herro._listener.wait(); time.sleep(0.3)
kb = keyboard.Controller()
F24, F23 = keyboard.KeyCode.from_vk(0x87), keyboard.KeyCode.from_vk(0x86)
kb.press(F24); time.sleep(0.5); kb.release(F24)   # dictation shortcut: swallowed
kb.press(F23); kb.release(F23)                     # ordinary key: passes through
time.sleep(0.3)
herro.stop(); outer.stop()
vks = [(kind, getattr(getattr(k, "value", k), "vk", None)) for kind, k in seen]
print("herro events:", events)
print("keys other hooks saw:", vks)
assert events == ["start", "stop"], events
assert (("down", 0x87) not in vks) and (("down", 0x86) in vks), vks
print("OK")
