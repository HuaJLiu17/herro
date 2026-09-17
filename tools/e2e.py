"""End-to-end check: hold the hotkey over a focused text box and verify the pasted text.

Run Herro first with HERRO_FAKE_AUDIO pointing at a WAV so no microphone is needed.
"""
import sys
import time
if "--unattended" not in sys.argv:
    sys.exit("This test types into windows. Run it only while nobody is using the PC: add --unattended.")
import tkinter as tk
from pynput.keyboard import Controller, Key

kb = Controller()
root = tk.Tk()
root.title("Herro e2e target")
text = tk.Text(root, width=80, height=6)
text.pack()
root.clipboard_clear()
root.clipboard_append("ORIGINAL CLIPBOARD")
result = {}


def step(i=0):
    if i == 0:
        import ctypes
        user32 = ctypes.windll.user32
        hwnd = int(root.wm_frame(), 16)
        # Windows only lets the process that received the last input take the foreground; tap Alt first.
        user32.keybd_event(0x12, 0, 0, 0); user32.keybd_event(0x12, 0, 2, 0)
        user32.SetForegroundWindow(hwnd)
        root.lift(); root.attributes("-topmost", True); root.focus_force(); text.focus_set()
        root.after(800, step, 1)
    elif i == 1:
        import ctypes
        fg = ctypes.windll.user32.GetForegroundWindow()
        mine = int(root.wm_frame(), 16)
        if fg != mine:
            print("test window is not in the foreground; not sending keys")
            root.destroy()
            return
        mode = sys.argv[1] if len(sys.argv) > 1 else "hold"
        if mode == "hold":
            kb.press(Key.ctrl_r); time.sleep(1.5); kb.release(Key.ctrl_r)
        elif mode == "handsfree":
            for _ in range(2):
                kb.press(Key.ctrl_r); time.sleep(0.08); kb.release(Key.ctrl_r); time.sleep(0.12)
            time.sleep(1.5)
            kb.press(Key.ctrl_r); time.sleep(0.08); kb.release(Key.ctrl_r)
        elif mode == "chord":  # Right Ctrl + Home is a shortcut, not dictation
            kb.press(Key.ctrl_r); time.sleep(0.4); kb.press(Key.home); kb.release(Key.home)
            time.sleep(1.0); kb.release(Key.ctrl_r)
        root.after(0, step, 2)
    elif i == 2:
        result["released"] = time.perf_counter()
        root.after(100, step, 3)
    elif i == 3:
        content = text.get("1.0", "end").strip()
        if content or time.perf_counter() - result["released"] > 8:
            result["text"] = text.get("1.0", "end")
            result["latency"] = time.perf_counter() - result["released"]
            root.after(1200, step, 4)
        else:
            root.after(50, step, 3)
    elif i == 4:
        result["clipboard"] = root.clipboard_get()
        root.destroy()


root.after(300, step)
root.mainloop()
print(f"pasted: {result.get('text')!r}")
print(f"release->paste: {result.get('latency', 0):.2f}s")
print(f"clipboard after: {result.get('clipboard')!r}")
