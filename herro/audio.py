"""Microphone capture and UI sound cues."""
from __future__ import annotations

import logging
import math
import os
import struct
import threading
import time
import wave
from pathlib import Path

import numpy as np
import sounddevice as sd

from .config import APP_DIR

log = logging.getLogger("herro.audio")
MAX_SECONDS = 600
PREROLL_SECONDS = 0.6  # audio kept from just before the key went down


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


class PreRoll:
    """The most recent second or so of audio, kept while the microphone is open.

    Opening the microphone takes ~80 ms, and people often start talking a moment before the key
    is down, so a dictation that starts with an already-open stream prepends this.
    """

    def __init__(self, seconds: float = PREROLL_SECONDS):
        self.seconds = seconds
        self._chunks: list[np.ndarray] = []
        self._samples = 0

    def add(self, chunk: np.ndarray, samplerate: int) -> None:
        keep = int(self.seconds * samplerate)
        self._chunks.append(chunk)
        self._samples += len(chunk)
        while self._chunks and self._samples - len(self._chunks[0]) >= keep:
            self._samples -= len(self._chunks.pop(0))

    def take(self, samplerate: int) -> np.ndarray:
        keep = int(self.seconds * samplerate)
        audio = np.concatenate(self._chunks) if self._chunks else np.zeros(0, np.float32)
        self.clear()
        return audio[-keep:] if len(audio) > keep else audio

    def clear(self) -> None:
        self._chunks, self._samples = [], 0


class Recorder:
    """Captures dictations, and can hold the microphone open between them.

    While it is open but not recording, audio goes only into the pre-roll ring buffer, which is
    overwritten continuously and never stored.
    """

    def __init__(self):
        self._chunks: list[np.ndarray] = []
        self._samples = 0
        self._stream: sd.InputStream | None = None
        self._lock = threading.Lock()
        self._recording = False
        self._preroll = PreRoll()
        self._close_at = 0.0
        self.warm_seconds = 0.0  # how long to keep the mic open after a dictation
        self.samplerate = 16_000
        self.level = 0.0
        self.peak = 0.0
        self._fake = os.environ.get("HERRO_FAKE_AUDIO")  # testing hook: replay a WAV instead of the mic
        threading.Thread(target=self._close_when_idle, name="herro-mic-idle", daemon=True).start()

    @property
    def active(self) -> bool:
        return self._recording

    @property
    def warm(self) -> bool:
        """The microphone is open and holding pre-roll, ready for the next dictation."""
        return self._stream is not None and not self._recording

    def start(self, device_name: str = "") -> None:
        if self._fake:
            with wave.open(self._fake) as w:
                self.samplerate = w.getframerate()
                data = np.frombuffer(w.readframes(w.getnframes()), np.int16).astype(np.float32) / 32768
            with self._lock:
                self._chunks, self._samples, self._recording = [data], len(data), True
            self.level = self.peak = 0.1
            return
        self._open(device_name)
        with self._lock:
            # Whatever was captured just before the key went down starts the recording.
            lead = self._preroll.take(self.samplerate)
            self._chunks = [lead] if len(lead) else []
            self._samples = len(lead)
            lead_rms = float(np.sqrt(np.mean(lead * lead))) if len(lead) else 0.0
            self.level, self.peak = lead_rms, lead_rms
            self._recording = True

    def _open(self, device_name: str) -> None:
        if self._stream is not None:
            if getattr(self._stream, "active", True) and not getattr(self._stream, "stopped", False):
                return
            log.warning("warm microphone stream is no longer active; reopening")
            self.close()
        device = _resolve(device_name)
        candidates = [None] if device is None else [device, None]
        last_error = None
        for dev in candidates:
            for rate in (16_000, None):
                try:
                    sr = rate or int(sd.query_devices(dev, "input")["default_samplerate"])
                    stream = sd.InputStream(samplerate=sr, channels=1, dtype="float32", device=dev,
                                            callback=self._callback)
                    stream.start()
                    self._stream, self.samplerate = stream, sr
                    label = (device_name or "Windows default") if dev == device else "Windows default (fallback)"
                    log.info("microphone open at %d Hz (%s)", sr, label)
                    return
                except Exception as exc:  # noqa: BLE001 - retry at the device's native rate or default input
                    last_error = exc
        raise RuntimeError(f"Could not open microphone: {last_error}")

    def _callback(self, indata, frames, time_info, status) -> None:
        if status:
            log.warning("microphone reported %s", status)
        mono = indata[:, 0].copy()
        with self._lock:
            if self._recording:
                if self._samples < MAX_SECONDS * self.samplerate:
                    self._chunks.append(mono)
                    self._samples += len(mono)
            else:
                self._preroll.add(mono, self.samplerate)
        rms = float(np.sqrt(np.mean(mono * mono))) if len(mono) else 0.0
        self.level = rms
        if self._recording:
            self.peak = max(self.peak, rms)

    def stop(self) -> tuple[np.ndarray, int]:
        with self._lock:
            audio = np.concatenate(self._chunks) if self._chunks else np.zeros(0, np.float32)
            self._chunks, self._samples, self._recording = [], 0, False
            self._preroll.clear()
        self.level = 0.0
        self._close_at = time.monotonic() + self.warm_seconds
        if self.warm_seconds <= 0:
            self.close()
        return audio, self.samplerate

    def cancel(self) -> None:
        self.stop()

    def close(self) -> None:
        """Release the microphone now (Windows stops showing it as in use)."""
        with self._lock:
            stream, self._stream = self._stream, None
            self._recording = False
            self._chunks, self._samples = [], 0
            self._preroll.clear()
        if stream is not None:
            try:
                stream.stop()
                stream.close()
            except Exception:  # noqa: BLE001 - the device may already be gone
                log.exception("could not close the microphone")

    def _close_when_idle(self) -> None:
        while True:
            time.sleep(0.5)
            if self._stream is not None and not self._recording and time.monotonic() > self._close_at:
                self.close()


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
