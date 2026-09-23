"""Microphone capture and UI sound cues."""
from __future__ import annotations

import logging
import math
import os
import struct
import threading
import wave
from pathlib import Path

import numpy as np
import sounddevice as sd

from .config import APP_DIR

log = logging.getLogger("herro.audio")
MAX_SECONDS = 600


def _mme_index() -> int | None:
    for i, api in enumerate(sd.query_hostapis()):
        if api["name"] == "MME":
            return i
    return None


def input_devices() -> list[str]:
    """Input devices under the MME host API (one entry per physical device)."""
    api = _mme_index()
    names = []
    for d in sd.query_devices():
        if d["max_input_channels"] > 0 and (api is None or d["hostapi"] == api):
            if d["name"] not in names and "Microsoft Sound Mapper" not in d["name"]:
                names.append(d["name"])
    return names


def _resolve(name: str) -> int | None:
    if not name:
        return None
    api = _mme_index()
    for i, d in enumerate(sd.query_devices()):
        if d["name"] == name and d["max_input_channels"] > 0 and (api is None or d["hostapi"] == api):
            return i
    log.warning("Microphone %r not found; using the default input", name)
    return None


SPEECH_FRAME_MS = 20
SPEECH_BRIDGE_MS = 250  # pauses shorter than this are part of speech, not a break


def speech_seconds(audio: np.ndarray, sr: int) -> float:
    """Seconds of actual speech in a clip: silence while the key is held doesn't count.

    Frames louder than the clip's own noise floor count as speech, and gaps shorter than
    SPEECH_BRIDGE_MS are bridged so ordinary pauses between words still count.
    """
    frame = max(1, int(sr * SPEECH_FRAME_MS / 1000))
    usable = len(audio) // frame * frame
    if usable < frame:
        return 0.0
    rms = np.sqrt((audio[:usable].reshape(-1, frame) ** 2).mean(axis=1))
    peak = float(rms.max())
    if peak < 0.004:  # nothing but silence
        return 0.0
    # The noise floor is estimated from the clip, but capped relative to the loudest frame so a
    # clip that is speech from end to end doesn't end up with a speech-level threshold.
    noise = float(np.percentile(rms, 10))
    voiced = rms > max(min(noise * 3, peak * 0.2), peak * 0.06, 0.003)

    bridge = max(1, SPEECH_BRIDGE_MS // SPEECH_FRAME_MS)
    gap = 0
    for i, is_voice in enumerate(voiced):
        if is_voice:
            if 0 < gap <= bridge and i > gap:  # short gap between two voiced runs
                voiced[i - gap:i] = True
            gap = 0
        else:
            gap += 1
    return float(voiced.sum()) * frame / sr


class Recorder:
    def __init__(self):
        self._chunks: list[np.ndarray] = []
        self._stream: sd.InputStream | None = None
        self._lock = threading.Lock()
        self.samplerate = 16_000
        self.level = 0.0
        self.peak = 0.0
        self._fake = os.environ.get("HERRO_FAKE_AUDIO")  # testing hook: replay a WAV instead of the mic

    @property
    def active(self) -> bool:
        return self._stream is not None or bool(self._fake and self._chunks)

    def start(self, device_name: str = "") -> None:
        self.cancel()
        self._chunks, self.level, self.peak = [], 0.0, 0.0
        if self._fake:
            with wave.open(self._fake) as w:
                self.samplerate = w.getframerate()
                data = np.frombuffer(w.readframes(w.getnframes()), np.int16).astype(np.float32) / 32768
            self._chunks = [data]
            self.level = self.peak = 0.1
            return
        device = _resolve(device_name)
        last_error = None
        for rate in (16_000, None):
            try:
                sr = rate or int(sd.query_devices(device, "input")["default_samplerate"])
                stream = sd.InputStream(samplerate=sr, channels=1, dtype="float32", device=device, callback=self._callback)
                stream.start()
                self._stream, self.samplerate = stream, sr
                return
            except Exception as exc:  # noqa: BLE001 - retry at the device's native rate
                last_error = exc
        raise RuntimeError(f"Could not open microphone: {last_error}")

    def _callback(self, indata, frames, time_info, status) -> None:
        mono = indata[:, 0].copy()
        with self._lock:
            if sum(len(c) for c in self._chunks) < MAX_SECONDS * self.samplerate:
                self._chunks.append(mono)
        rms = float(np.sqrt(np.mean(mono * mono))) if len(mono) else 0.0
        self.level = rms
        self.peak = max(self.peak, rms)

    def stop(self) -> tuple[np.ndarray, int]:
        if self._stream is not None:
            try:
                self._stream.stop()
                self._stream.close()
            finally:
                self._stream = None
        with self._lock:
            audio = np.concatenate(self._chunks) if self._chunks else np.zeros(0, np.float32)
            self._chunks = []
        self.level = 0.0
        return audio, self.samplerate

    def cancel(self) -> None:
        self.stop()


# --- sound cues -----------------------------------------------------------
def _write_tone(path: Path, freqs: list[float], ms: int = 70, volume: float = 0.18) -> None:
    sr = 44_100
    frames = bytearray()
    per = int(sr * ms / 1000)
    for f in freqs:
        for i in range(per):
            env = min(1.0, i / (sr * 0.005), (per - i) / (sr * 0.02))
            frames += struct.pack("<h", int(32767 * volume * env * math.sin(2 * math.pi * f * i / sr)))
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(sr)
        w.writeframes(bytes(frames))


_SOUNDS = {"start": [660.0, 990.0], "stop": [880.0, 587.0], "error": [300.0, 220.0]}


def play(name: str) -> None:
    import winsound

    path = APP_DIR / f"sound-{name}.wav"
    if not path.exists():
        _write_tone(path, _SOUNDS[name])
    winsound.PlaySound(str(path), winsound.SND_FILENAME | winsound.SND_ASYNC | winsound.SND_NODEFAULT)
