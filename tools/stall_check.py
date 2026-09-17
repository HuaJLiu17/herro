"""Measure how long Windows holds a keystroke while Herro's main process is busy.

Old design: hook inside the app process. New design: hook in the helper process.
Only F23 is pressed (no app uses it); nothing is typed anywhere.
"""
import subprocess, sys, time, textwrap
sys.path.insert(0, ".")
PY = sys.executable

OBSERVER = textwrap.dedent("""
    import time, sys
    from pynput import keyboard
    def f(msg, data):
        if data.vkCode == 0x86 and msg == 0x100:
            print(f"seen {time.time():.3f}", flush=True)
        return False
    l = keyboard.Listener(win32_event_filter=f); l.start(); l.wait()
    print("ready", flush=True); time.sleep(8)
""")
INJECTOR = textwrap.dedent("""
    import time, ctypes
    time.sleep(1.0)
    print(f"sent {time.time():.3f}", flush=True)
    ctypes.windll.user32.keybd_event(0x86, 0, 0, 0); ctypes.windll.user32.keybd_event(0x86, 0, 2, 0)
""")


def run(mode):
    obs = subprocess.Popen([PY, "-c", OBSERVER], stdout=subprocess.PIPE, text=True)
    assert obs.stdout.readline().strip() == "ready"
    if mode == "in-process":
        from herro.hotkey import HotkeyListener
        h = HotkeyListener("135", *[lambda *a: None] * 4)
        h.start(); h._listener.wait()
    else:
        from herro.hotkey_host import HotkeyClient
        h = HotkeyClient("135", *[lambda *a: None] * 4)
        h.start(); time.sleep(1.5)
    inj = subprocess.Popen([PY, "-c", INJECTOR], stdout=subprocess.PIPE, text=True)
    time.sleep(0.3)
    t = time.perf_counter()
    sum(range(150_000_000))  # holds the GIL, like loading the model does
    stall = time.perf_counter() - t
    sent = float(inj.stdout.readline().split()[1])
    obs.wait()
    seen = [float(l.split()[1]) for l in obs.stdout.read().splitlines() if l.startswith("seen")]
    h.stop()
    delay = f"{(seen[0] - sent) * 1000:.0f} ms" if seen else "never delivered to the next hook"
    print(f"{mode:12} app busy {stall:.1f}s -> keystroke held by Windows for {delay}")


run(sys.argv[1])
