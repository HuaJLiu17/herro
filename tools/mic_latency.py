"""Measure how long the microphone takes to start delivering audio (timings only, no audio kept)."""
import sys, time
import numpy as np, sounddevice as sd

def api_index(name):
    for i, a in enumerate(sd.query_hostapis()):
        if a["name"] == name:
            return i
    return None

def default_input_for(api):
    info = sd.query_hostapis(api)
    return info["default_input_device"]

for api_name in ("MME", "Windows WASAPI", "Windows DirectSound"):
    api = api_index(api_name)
    if api is None:
        print(f"{api_name}: not available"); continue
    device = default_input_for(api)
    if device < 0:
        print(f"{api_name}: no default input"); continue
    lags = []
    for _ in range(3):
        first = {}
        def cb(indata, frames, t, status):
            first.setdefault("at", time.perf_counter())
        try:
            t0 = time.perf_counter()
            with sd.InputStream(samplerate=16000, channels=1, dtype="float32", device=device, callback=cb):
                while "at" not in first and time.perf_counter() - t0 < 2:
                    time.sleep(0.001)
            lags.append((first.get("at", t0 + 2) - t0) * 1000)
        except Exception as e:
            print(f"{api_name}: {type(e).__name__}: {e}"); break
        time.sleep(0.2)
    if lags:
        name = sd.query_devices(device)["name"][:28]
        print(f"{api_name:20} {name:30} first audio after {min(lags):6.0f}-{max(lags):.0f} ms")
