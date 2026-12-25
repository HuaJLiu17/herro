"""Local speech recognition with Bark Pro and optional Whisper Turbo."""
from __future__ import annotations

import logging
import os
import threading

import numpy as np

os.environ.setdefault("HF_HUB_DISABLE_SYMLINKS_WARNING", "1")

DEFAULT_MODEL = "bark_pro"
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


from .context import COMMON_WORDS

_PUNCT_STRIP = "\"'“”‘’(),.!?;:…-"


def split_long(audio: np.ndarray, sr: int = SAMPLE_RATE) -> list[np.ndarray]:
    """Cut audio longer than MAX_CHUNK_S at its quietest 200 ms pause between 10 s and the limit."""
    max_len = MAX_CHUNK_S * sr
    win = sr // 10
    chunks, start = [], 0
    while len(audio) - start > max_len:
        lo, hi = start + 10 * sr, start + max_len
        n = (hi - lo) // win
        energy = (audio[lo : lo + n * win].reshape(n, win) ** 2).mean(axis=1)
        if len(energy) >= 2:
            # Score adjacent 100 ms frames (200 ms total) so a real breath pause beats a single
            # stop-consonant closure inside a word.
            pair = energy[:-1] + energy[1:]
            cut = lo + (int(np.argmin(pair)) + 1) * win
        else:
            cut = lo + int(np.argmin(energy)) * win + win // 2
        chunks.append(audio[start:cut])
        start = cut
    chunks.append(audio[start:])
    return chunks


def join_chunks(parts: list[str]) -> str:
    """Stitch multi-chunk transcripts without mid-sentence periods or false Title-case starts."""
    clean_parts = [p.strip() for p in parts if p and p.strip()]
    if not clean_parts:
        return ""
    out = clean_parts[0]
    for nxt in clean_parts[1:]:
        if out.endswith(".") and nxt[0].islower():
            # The recognizer ended the first chunk with a period, but the next continues lowercase.
            out = out[:-1].rstrip()
        elif out[-1] not in ".!?" and nxt[0].isupper():
            # Previous chunk ended mid-sentence; lowercase an ordinary Title-case word at the seam.
            first = nxt.split()[0]
            bare = first.strip(_PUNCT_STRIP)
            if first[:1].isupper() and first[1:].islower() and bare.lower() in COMMON_WORDS:
                nxt = nxt[0].lower() + nxt[1:]
        out = f"{out} {nxt}"
    return out


class Engine:
    def __init__(self):
        self._model = None
        self._lock = threading.Lock()
        self._load_lock = threading.Lock()
        self._finished = threading.Event()
        self.ready = threading.Event()
        self.backend = ""
        self.model_key = ""
        self.error = ""
        self.warning = ""

    def load(self, device: str, model: str = DEFAULT_MODEL, language: str = "auto") -> str:
        """Load the selected local model and surface any load or warm-up error."""
        if model not in ("bark_pro", "bark_pro_int8", "whisper_turbo") or device not in ("gpu", "cpu"):
            raise ValueError("unknown speech model or device")
        with self._load_lock:
            self.ready.clear()
            self._finished.clear()
            self.error = ""
            self.warning = ""
            try:
                with self._lock:
                    self._model = None
                    self.model_key = ""
                    self.backend = ""
                    if model == "whisper_turbo":
                        from .whisper import WhisperRecognizer

                        self._model = WhisperRecognizer.load(language)
                        self.model_key = "whisper_turbo"
                        self.backend = self._model.backend
                    else:
                        from .bark import BarkRecognizer

                        candidate = (BarkRecognizer.load(device, quantized=True) if model == "bark_pro_int8"
                                     else BarkRecognizer.load(device))
                        candidate.recognize(np.zeros(SAMPLE_RATE, np.float32))
                        self._model = candidate
                        self.model_key = model
                        self.backend = candidate.backend
                    log.info("Loaded %s on %s", self.model_key, self.backend)
                    self.ready.set()
                    return self.backend
            except Exception as exc:
                self.error = str(exc)
                raise
            finally:
                self._finished.set()

    def transcribe(self, audio: np.ndarray, sr: int) -> str:
        if len(audio) == 0:
            return ""
        if not self._finished.wait(timeout=600) or not self.ready.is_set():
            raise RuntimeError(self.error or "speech model is not loaded")
        audio = resample(audio.astype(np.float32), sr)
        parts = []
        with self._lock:
            if self._model is None:
                raise RuntimeError(self.error or "speech model is not loaded")
            for chunk in split_long(audio):
                if len(chunk) >= SAMPLE_RATE // 10:
                    parts.append(self._model.recognize(chunk).strip())
        return join_chunks(parts)
