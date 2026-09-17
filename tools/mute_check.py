"""Check muting against a silent tone played by a child process (your own audio is not touched)."""
import subprocess, sys, textwrap, threading, time
sys.path.insert(0, ".")
from herro.mute import STATE_FILE, AudioMuter

PLAYER = textwrap.dedent("""
    import numpy as np, sounddevice as sd, time
    t = np.zeros(16000 * 20, np.float32)  # 20 s of silence still makes an active audio session
    sd.play(t, 16000); time.sleep(20)
""")
player = subprocess.Popen([sys.executable, "-c", PLAYER])
time.sleep(2)


def state(m, pid):
    out = {}
    done = threading.Event()

    def look():
        for c, v in m._sessions():
            if c.GetProcessId() in pid:
                out["muted"] = v.GetMute()
        done.set()

    m._jobs.put(look); done.wait(5)
    return out.get("muted")


pids = {player.pid}
# The venv launcher starts the real interpreter as a child; include it.
kids = subprocess.run(["powershell", "-NoProfile", "-Command",
                       f"(Get-CimInstance Win32_Process -Filter 'ParentProcessId={player.pid}').ProcessId"],
                      capture_output=True, text=True).stdout.split()
pids |= {int(k) for k in kids}
m = AudioMuter()
print("before:", state(m, pids))
m.mute_others(pids); time.sleep(0.5)
print("while dictating:", state(m, pids), "| crash file written:", STATE_FILE.exists())
m.restore(); time.sleep(0.5)
print("after:", state(m, pids), "| crash file removed:", not STATE_FILE.exists())

# Simulate a crash while muted: a fresh muter must restore the session.
m.mute_others(pids); time.sleep(0.5)
m._muted = []  # forget, as a crashed process would
m2 = AudioMuter(); time.sleep(1)
print("restored after crash:", state(m2, pids) == 0, "| crash file removed:", not STATE_FILE.exists())
player.kill()
