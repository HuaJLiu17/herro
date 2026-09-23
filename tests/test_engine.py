import numpy as np
from herro.engine import SAMPLE_RATE, resample


def test_resample_empty():
    empty = np.zeros(0, np.float32)
    res = resample(empty, 48_000)
    assert len(res) == 0
    assert isinstance(res, np.ndarray)


def test_resample_same_rate():
    audio = np.ones(100, dtype=np.float32)
    res = resample(audio, SAMPLE_RATE)
    assert np.array_equal(res, audio)


def test_resample_different_rate():
    # 1 second of 48kHz audio -> 16kHz audio
    audio = np.ones(48_000, dtype=np.float32)
    res = resample(audio, 48_000)
    assert len(res) == SAMPLE_RATE


def test_speech_seconds_ignores_pauses():
    from herro.audio import speech_seconds
    sr = 16_000
    rng = np.random.default_rng(0)
    talk = (rng.normal(0, 0.12, sr) * 1).astype(np.float32)          # 1 s of speech-like noise
    quiet = (rng.normal(0, 0.0005, 4 * sr)).astype(np.float32)       # 4 s of near-silence
    clip = np.concatenate([talk, quiet, talk])
    assert len(clip) / sr == 6.0
    assert 1.6 < speech_seconds(clip, sr) < 2.6                      # ~2 s of speech, not 6

    # Short gaps between words still count as speech
    gap = (rng.normal(0, 0.0005, sr // 10)).astype(np.float32)       # 100 ms
    words = np.concatenate([talk, gap, talk])
    assert speech_seconds(words, sr) > 2.0

    assert speech_seconds(np.zeros(sr, np.float32), sr) == 0.0
    assert speech_seconds(np.zeros(0, np.float32), sr) == 0.0
