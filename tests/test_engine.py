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
