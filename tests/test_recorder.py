import numpy as np

from herro.audio import PREROLL_SECONDS, PreRoll, Recorder

SR = 16_000


def test_preroll_keeps_only_the_recent_tail():
    roll = PreRoll(seconds=0.5)
    for i in range(20):  # 20 x 100 ms = 2 s of audio through a 0.5 s buffer
        roll.add(np.full(SR // 10, float(i), np.float32), SR)
    tail = roll.take(SR)
    assert len(tail) <= int(0.5 * SR)
    assert tail[-1] == 19.0 and tail[0] >= 14.0  # only the newest chunks survived
    assert len(roll.take(SR)) == 0  # taking clears it


def test_recording_starts_with_the_audio_before_the_key(monkeypatch):
    rec = Recorder()
    rec._fake = None
    rec._stream = object()  # pretend the mic is already open (warm from a previous dictation)
    rec.samplerate = SR
    block = np.full(SR // 10, 0.2, np.float32)
    for _ in range(10):  # a second of room audio while idle
        rec._callback(block.reshape(-1, 1), len(block), None, None)
    assert not rec.active

    rec.start()
    assert rec.active
    rec._callback(np.full((SR // 10, 1), 0.9, np.float32), SR // 10, None, None)
    audio, sr = rec.stop()
    assert sr == SR
    lead = int(PREROLL_SECONDS * SR)
    assert len(audio) == lead + SR // 10  # pre-roll plus what was said after the key
    assert audio[0] == 0.2 and audio[-1] == 0.9  # the moment before the key comes first
    assert not rec.active


def test_cold_start_has_no_preroll():
    rec = Recorder()
    rec._fake = None
    rec._stream = object()
    rec.samplerate = SR
    rec.start()  # nothing buffered yet
    rec._callback(np.full((SR // 10, 1), 0.5, np.float32), SR // 10, None, None)
    audio, _ = rec.stop()
    assert len(audio) == SR // 10


def test_stop_without_warm_closes_the_microphone():
    rec = Recorder()
    rec._fake = None
    closed = []
    rec._stream = type("S", (), {"stop": lambda self: closed.append("stop"), "close": lambda self: closed.append("close")})()
    rec.warm_seconds = 0
    rec.start()
    rec.stop()
    assert closed == ["stop", "close"] and rec._stream is None


def test_preroll_initializes_peak():
    rec = Recorder()
    rec._fake = None
    rec._stream = object()
    rec.samplerate = SR
    block = np.full((SR // 10, 1), 0.25, np.float32)
    rec._callback(block, len(block), None, None)
    rec.start()
    assert abs(rec.peak - 0.25) < 1e-5
    rec.stop()


def test_reopens_dead_warm_stream_and_falls_back_to_default_device(monkeypatch):
    import herro.audio as audio_mod

    rec = Recorder()
    rec._fake = None
    closed = []
    # A warm stream that died while idle (active == False)
    rec._stream = type(
        "DeadStream",
        (),
        {"active": False, "stop": lambda self: closed.append("stop"), "close": lambda self: closed.append("close")},
    )()

    opened_devices = []

    class FakeInputStream:
        def __init__(self, samplerate, channels, dtype, device, callback):
            opened_devices.append((device, samplerate))
            if device == 42:
                raise RuntimeError("Unplugged USB mic")
            self.active = True

        def start(self):
            pass

    monkeypatch.setattr(audio_mod, "_resolve", lambda name: 42)
    monkeypatch.setattr(audio_mod.sd, "query_devices", lambda dev=None, kind=None: {"default_samplerate": 48_000})
    monkeypatch.setattr(audio_mod.sd, "InputStream", FakeInputStream)

    rec._open("Unplugged Mic")
    assert closed == ["stop", "close"]
    assert opened_devices == [(42, 16_000), (42, 48_000), (None, 16_000)]
    assert rec.samplerate == 16_000

