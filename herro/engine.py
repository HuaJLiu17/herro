"""Parakeet TDT 0.6B v3 speech-to-text via ONNX Runtime."""
from __future__ import annotations

import logging
import os
import threading
import time

import numpy as np

os.environ.setdefault("HF_HUB_DISABLE_SYMLINKS_WARNING", "1")

MODEL_NAME = "nemo-parakeet-tdt-0.6b-v3"  # ONNX export: istupakov/parakeet-tdt-0.6b-v3-onnx
SAMPLE_RATE = 16_000
MAX_CHUNK_S = 24  # the model is reliable up to ~25-30 s per pass

log = logging.getLogger("herro.engine")


def resample(audio: np.ndarray, sr: int) -> np.ndarray:
    if len(audio) == 0 or sr == SAMPLE_RATE:
        return audio
    n = int(len(audio) * SAMPLE_RATE / sr)
    if n == 0:
        return np.zeros(0, np.float32)
    return np.interp(np.linspace(0, len(audio) - 1, n), np.arange(len(audio)), audio).astype(np.float32)


def split_long(audio: np.ndarray, sr: int = SAMPLE_RATE) -> list[np.ndarray]:
    """Cut audio longer than MAX_CHUNK_S at its quietest point between 14 s and the limit."""
    max_len = MAX_CHUNK_S * sr
    win = sr // 10
    chunks, start = [], 0
    while len(audio) - start > max_len:
        lo, hi = start + 14 * sr, start + max_len
        n = (hi - lo) // win
        energy = (audio[lo : lo + n * win].reshape(n, win) ** 2).mean(axis=1)
        cut = lo + int(np.argmin(energy)) * win + win // 2
        chunks.append(audio[start:cut])
        start = cut
    chunks.append(audio[start:])
    return chunks


class Engine:
    def __init__(self):
        self._model = None
        self._lock = threading.Lock()
        self.ready = threading.Event()
        self.backend = ""
        self.error = ""

    def load(self, device: str) -> str:
        """Load the model (downloading it on first use). Returns a description of the backend."""
        import onnx_asr

        self.ready.clear()
        self.error = ""
        attempts = []
        if device == "gpu":
            attempts.append(("GPU · DirectML", None, ["DmlExecutionProvider", "CPUExecutionProvider"]))
        attempts.append(("CPU · int8", "int8", ["CPUExecutionProvider"]))
        for label, quant, providers in attempts:
            try:
                t = time.perf_counter()
                model = onnx_asr.load_model(MODEL_NAME, quantization=quant, providers=providers)
                model.recognize(np.zeros(SAMPLE_RATE, np.float32))  # warm-up
                with self._lock:
                    self._model = model
                self.backend = label
                log.info("Loaded %s on %s in %.1fs", MODEL_NAME, label, time.perf_counter() - t)
                self.ready.set()
                return label
            except Exception as exc:  # noqa: BLE001 - fall through to the next backend
                log.exception("Could not load model on %s", label)
                self.error = str(exc)
        raise RuntimeError(self.error or "model failed to load")

    def transcribe(self, audio: np.ndarray, sr: int) -> str:
        if len(audio) == 0:
            return ""
        if not self.ready.wait(timeout=600):
            raise RuntimeError("speech model is not loaded")
        audio = resample(audio.astype(np.float32), sr)
        parts = []
        with self._lock:
            for chunk in split_long(audio):
                if len(chunk) >= SAMPLE_RATE // 10:
                    parts.append(self._model.recognize(chunk).strip())
        return " ".join(p for p in parts if p)
