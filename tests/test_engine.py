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


def test_join_chunks_stitches_seams():
    from herro.engine import join_chunks

    assert (
        join_chunks(["Open the AI Video Studio.", "folder and check the slate."])
        == "Open the AI Video Studio folder and check the slate."
    )
    assert (
        join_chunks(["And then and then", "Write up the plan for the recommendations."])
        == "And then and then write up the plan for the recommendations."
    )
    assert join_chunks(["We are trying to", "Have a clean pipeline."]) == "We are trying to have a clean pipeline."
    assert join_chunks(["First sentence.", "Second sentence."]) == "First sentence. Second sentence."
    assert join_chunks(["Talk to", "Claude about it."]) == "Talk to Claude about it."


def test_split_long_prefers_200ms_pause_over_single_frame_dip():
    from herro.engine import split_long

    sr = 16_000
    audio = np.full(30 * sr, 0.2, np.float32)
    # 100 ms stop-consonant closure at 18.0 s (zero, but adjacent frames are loud 0.2)
    audio[18 * sr : int(18.1 * sr)] = 0.0
    # 200 ms breath pause at 12.0 s (quiet 0.01 across two 100 ms frames)
    audio[12 * sr : int(12.2 * sr)] = 0.01
    chunks = split_long(audio, sr)
    assert abs(len(chunks[0]) / sr - 12.1) < 0.15

