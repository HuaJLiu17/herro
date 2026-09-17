"""Compare Parakeet load and transcription speed across quantization/provider choices."""
import sys, time, wave
import numpy as np
import onnx_asr

with wave.open(sys.argv[1] if len(sys.argv) > 1 else "tools/sample.wav") as w:
    audio = np.frombuffer(w.readframes(w.getnframes()), np.int16).astype(np.float32) / 32768
dur = len(audio) / 16000
for quant, providers in [("int8", ["CPUExecutionProvider"]), (None, ["CPUExecutionProvider"]), (None, ["DmlExecutionProvider", "CPUExecutionProvider"])]:
    t = time.perf_counter()
    try:
        m = onnx_asr.load_model("nemo-parakeet-tdt-0.6b-v3", quantization=quant, providers=providers)
    except Exception as e:
        print(quant, providers[0], "FAILED", e); continue
    load = time.perf_counter() - t
    m.recognize(audio)  # warm-up
    t = time.perf_counter(); text = m.recognize(audio); run = time.perf_counter() - t
    print(f"{quant or 'fp32':5} {providers[0]:22} load {load:5.1f}s  {dur:.1f}s audio -> {run:.3f}s  | {text}")
