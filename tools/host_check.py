"""End-to-end check of the hotkey helper using F24 (a key no app uses)."""
import subprocess, sys, textwrap, time
sys.path.insert(0, ".")
from pynput import keyboard
from herro.hotkey_host import HotkeyClient

events, captured = [], []
c = HotkeyClient("135", lambda: events.append("start"), lambda: events.append("stop"),
                 lambda q: events.append("cancel"), lambda: events.append("lock"))
c.start(); time.sleep(1.5)
kb = keyboard.Controller(); F24 = keyboard.KeyCode.from_vk(0x87)
kb.press(F24); time.sleep(0.2); held = c.is_down; time.sleep(0.4); kb.release(F24); time.sleep(0.3)
print("hold:", events, "| is_down while held:", held, "| after:", c.is_down)
assert events == ["start", "stop"] and held and not c.is_down

c.enabled = False; time.sleep(0.2)
kb.press(F24); time.sleep(0.5); kb.release(F24); time.sleep(0.3)
print("paused:", events)
assert events == ["start", "stop"]
c.enabled = True

c.capture(lambda keys, done: captured.append((keys, done))); time.sleep(0.3)
kb.press(F24); kb.release(F24); time.sleep(0.3)
print("capture:", captured)
assert captured[-1] == ((0x87,), True)

pid = c._proc.pid
c.stop()
print("helper exited on stop:", c._proc.poll() is not None)

# If the app itself dies, the helper must go too.
APP = textwrap.dedent("""
    import sys, time; sys.path.insert(0, ".")
    from herro.hotkey_host import HotkeyClient
    c = HotkeyClient("135", *[lambda *a: None] * 4); c.start()
    print(c._proc.pid, flush=True); time.sleep(60)
""")
app = subprocess.Popen([sys.executable, "-c", APP], stdout=subprocess.PIPE, text=True)
helper_pid = int(app.stdout.readline()); time.sleep(1.5)
app.kill(); time.sleep(1.5)
alive = subprocess.run(["tasklist", "/FI", f"PID eq {helper_pid}", "/NH"], capture_output=True, text=True).stdout
print("helper gone after app was killed:", str(helper_pid) not in alive)
assert str(helper_pid) not in alive
print("OK")
