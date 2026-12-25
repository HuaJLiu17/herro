"""Inference-boundary behavior retained while removing avoidable host overhead."""
import gc
import io
import struct
import sys
import types
import weakref

import numpy as np
import pytest

from herro.asr_worker import _audio, serve


@pytest.mark.parametrize('values', [
    [0.0, -0.0, 0.1, -0.5, np.finfo(np.float32).max],
    [float('nan')], [float('inf')], [float('-inf')],
])
def test_vectorized_audio_validation_matches_fake_path(values):
    payload = struct.pack('<' + 'f' * len(values), *values)
    request = dict(sample_count=len(values), sample_rate=16000, channels=1, format='f32le')
    if all(np.isfinite(value) for value in values):
        result = _audio(request, payload)
        assert result.base is payload
        assert np.array_equal(result, np.asarray(values, dtype=np.float32))
        assert _audio(request, payload, array=False) is None
    else:
        for array in (True, False):
            with pytest.raises(ValueError, match='nonfinite'):
                _audio(request, payload, array=array)


@pytest.mark.parametrize('warmup_fails', [False, True])
def test_model_switch_releases_bark_before_loading_whisper(monkeypatch, warmup_fails):
    old = []
    new = []

    class Bark:
        backend = 'synthetic Bark ownership test'

        @classmethod
        def load(cls, _device):
            instance = cls()
            old.append(weakref.ref(instance))
            return instance

        def recognize(self, _audio):
            if warmup_fails:
                raise RuntimeError('synthetic warmup failure')
            return ''

    class Whisper:
        backend = 'synthetic Whisper ownership test'

        @classmethod
        def load(cls, _language):
            gc.collect()
            assert old[0]() is None, 'the previous Bark model must not overlap the next model load'
            instance = cls()
            new.append(weakref.ref(instance))
            return instance

    for name, class_name, recognizer in (
            ('herro.bark', 'BarkRecognizer', Bark),
            ('herro.whisper', 'WhisperRecognizer', Whisper)):
        module = types.ModuleType(name)
        setattr(module, class_name, recognizer)
        monkeypatch.setitem(sys.modules, name, module)
    common = dict(protocol=1, session_id=0, worker_epoch=3)
    requests = [dict(common, kind='Hello', request_id=1, model_generation=0),
                dict(common, kind='LoadModel', request_id=2, model_generation=1,
                     model='bark_pro', device='cpu', language='auto'),
                dict(common, kind='LoadModel', request_id=3, model_generation=2,
                     model='whisper_turbo', device='cpu', language='auto')]

    def read_next():
        if requests:
            return requests.pop(0), b''
        gc.collect()
        assert old[0]() is None
        assert new[0]() is not None
        return None

    assert serve(read_next, io.BytesIO()) == 0
