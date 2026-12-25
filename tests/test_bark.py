"""Integration contracts that can be verified without downloading model weights."""
from contextlib import nullcontext
from types import SimpleNamespace

import numpy as np
import pytest

from herro.bark import BarkRecognizer, LEADING_SILENCE, MODEL_DIR, SAMPLE_RATE
from herro.engine import Engine


@pytest.mark.parametrize('bias', [False, True])
def test_small_int8_placeholder_restores_exact_weights_metadata_and_output(bias):
    torch = pytest.importorskip('torch')
    from herro.bark import _int8_linear_placeholder
    generator = torch.Generator().manual_seed(123)
    source = torch.nn.Linear(12, 9, bias=bias, device='meta')
    expected = torch.ao.nn.quantized.dynamic.Linear(12, 9, bias, dtype=torch.qint8)
    weight = torch.quantize_per_tensor(torch.randn(9, 12, generator=generator), .02, 0, torch.qint8)
    expected.set_weight_bias(weight, torch.randn(9, generator=generator) if bias else None)
    candidate = _int8_linear_placeholder(torch, source)
    assert candidate.weight().numel() == 1
    candidate.load_state_dict(expected.state_dict(), strict=True)
    assert (candidate.in_features, candidate.out_features) == (12, 9)
    assert torch.equal(candidate.weight().int_repr(), expected.weight().int_repr())
    inputs = torch.randn(5, 12, generator=generator)
    assert torch.equal(candidate(inputs), expected(inputs))


class Recognizer:
    backend = 'Bark 3.0 Pro / CPU FP32'

    def __init__(self):
        self.audio = []

    def recognize(self, audio):
        self.audio.append(audio.copy())
        return 'A transcript.'


def test_bark_frontend_preserves_audio_and_adds_evaluated_silence():
    seen = {}
    class Inputs(dict):
        def to(self, device, dtype):
            seen['placement'] = (device, dtype)
            return self

    class Processor:
        def __call__(self, audio, **kwargs):
            seen['audio'] = audio
            seen['kwargs'] = kwargs
            return Inputs(features='features')

        def batch_decode(self, ids, **kwargs):
            assert ids == 'tokens'
            assert kwargs == {'skip_special_tokens': True}
            return ['  Hello, Herro.  ']

    model = SimpleNamespace(generate=lambda **kwargs: SimpleNamespace(sequences='tokens'))
    torch = SimpleNamespace(inference_mode=nullcontext)
    recognizer = BarkRecognizer(model, Processor(), torch, 'cpu', 'float32', 'CPU')
    audio = np.array([0.1, -0.2, 0.3], np.float32)
    assert recognizer.recognize(audio) == 'Hello, Herro.'
    assert len(seen['audio']) == len(audio) + LEADING_SILENCE
    np.testing.assert_array_equal(seen['audio'][:LEADING_SILENCE], 0)
    np.testing.assert_array_equal(seen['audio'][LEADING_SILENCE:], audio)
    assert seen['kwargs'] == {'sampling_rate': SAMPLE_RATE, 'return_tensors': 'pt'}
    assert seen['placement'] == ('cpu', 'float32')
    assert recognizer.recognize(np.zeros(0)) == ''
    with pytest.raises(ValueError, match='mono'):
        recognizer.recognize(np.zeros((2, 2)))


@pytest.mark.parametrize('available,bf16,preference,expected', [
    (False, False, 'gpu', 'cpu'), (True, True, 'gpu', 'cuda'),
    (True, False, 'gpu', 'cuda'), (True, True, 'cpu', 'cpu'),
])
def test_bark_device_selection_and_offline_loading(monkeypatch, available, bf16, preference, expected):
    import sys
    from pathlib import Path

    monkeypatch.setattr(Path, 'is_file', lambda path: True)
    seen = {}
    class Model:
        @classmethod
        def from_pretrained(cls, path, **kwargs):
            seen['model'] = (path, kwargs)
            return cls()
        def to(self, device):
            seen['device'] = device
            return self
        def eval(self):
            return self

    class Processor:
        @classmethod
        def from_pretrained(cls, path, **kwargs):
            seen['processor'] = (path, kwargs)
            return cls()

    torch = SimpleNamespace(
        cuda=SimpleNamespace(is_available=lambda: available, is_bf16_supported=lambda: bf16),
        bfloat16='bf16', float32='fp32',
    )
    monkeypatch.setitem(sys.modules, 'torch', torch)
    monkeypatch.setitem(sys.modules, 'transformers', SimpleNamespace(
        ParakeetProcessor=Processor, ParakeetForTDT=Model,
    ))
    stages = []
    recognizer = BarkRecognizer.load(preference, profile=lambda name, started, ended, cpu: stages.append(name))
    assert stages == ['torch_import', 'transformers_classes_import', 'processor_load',
                      'weights_load', 'device_transfer', 'eval_mode']
    assert seen['device'] == expected
    assert recognizer.dtype == ('bf16' if expected == 'cuda' and bf16 else 'fp32')
    for name in ('model', 'processor'):
        assert seen[name][0] == str(MODEL_DIR)
        assert seen[name][1]['local_files_only'] is True
        assert seen[name][1]['trust_remote_code'] is False
    if preference == 'gpu' and not available:
        assert 'CUDA unavailable' in recognizer.backend


def test_default_engine_loads_bark_and_still_splits_long_audio(monkeypatch):
    recognizer = Recognizer()
    monkeypatch.setattr(BarkRecognizer, 'load', lambda device: recognizer)
    engine = Engine()
    assert engine.load('cpu') == recognizer.backend
    assert engine.ready.is_set() and engine.model_key == 'bark_pro'
    assert len(recognizer.audio) == 1  # model warm-up
    audio = np.ones(30 * SAMPLE_RATE, np.float32)
    assert engine.transcribe(audio, SAMPLE_RATE) == 'A transcript. A transcript.'
    assert sum(map(len, recognizer.audio[1:])) == len(audio)
    assert all(len(chunk) <= 24 * SAMPLE_RATE for chunk in recognizer.audio[1:])


def test_failed_bark_load_reports_error_without_loading_another_model(monkeypatch):
    def fail(device):
        raise RuntimeError('weights not installed')
    monkeypatch.setattr(BarkRecognizer, 'load', fail)
    engine = Engine()
    with pytest.raises(RuntimeError, match='weights not installed'):
        engine.load('cpu')
    assert engine.model_key == '' and engine._model is None
    assert not engine.ready.is_set() and engine._finished.is_set()
    assert engine.error == 'weights not installed'


def test_failed_bark_warmup_leaves_engine_unavailable(monkeypatch):
    class Broken(Recognizer):
        def recognize(self, audio):
            raise RuntimeError('warmup failed')
    monkeypatch.setattr(BarkRecognizer, 'load', lambda device: Broken())
    engine = Engine()
    with pytest.raises(RuntimeError, match='warmup failed'):
        engine.load('gpu')
    assert engine.model_key == '' and engine._model is None
    assert not engine.ready.is_set() and engine._finished.is_set()
    assert engine.error == 'warmup failed'


def test_removed_parakeet_selection_is_rejected_before_loading(monkeypatch):
    monkeypatch.setattr(BarkRecognizer, 'load', lambda device: pytest.fail('Bark should not load'))
    engine = Engine()
    with pytest.raises(ValueError, match='unknown speech model'):
        engine.load('cpu', 'parakeet')
    assert engine.model_key == '' and engine._model is None
    assert not engine.ready.is_set()


def test_total_load_failure_unblocks_transcription_with_real_error(monkeypatch):
    def fail(*args):
        raise RuntimeError('models unavailable')
    monkeypatch.setattr(BarkRecognizer, 'load', fail)
    engine = Engine()
    with pytest.raises(RuntimeError, match='models unavailable'):
        engine.load('cpu')
    assert not engine.ready.is_set() and engine._finished.is_set()
    with pytest.raises(RuntimeError, match='models unavailable'):
        engine.transcribe(np.ones(SAMPLE_RATE, np.float32), SAMPLE_RATE)


def test_existing_settings_gain_bark_default_without_losing_preferences(monkeypatch, tmp_path):
    import json
    from herro import config

    path = tmp_path / 'settings.json'
    path.write_text(json.dumps({'device': 'cpu', 'hotkey': '165', 'remove_fillers': False}), encoding='utf-8')
    monkeypatch.setattr(config, 'SETTINGS_PATH', path)
    settings = config.Settings.load()
    assert settings.speech_model == 'bark_pro'
    assert settings.device == 'cpu' and settings.hotkey == '165'
    assert settings.remove_fillers is False
    settings.speech_model = 'whisper_turbo'
    settings.save()
    assert config.Settings.load().speech_model == 'whisper_turbo'


def test_unknown_model_setting_is_migrated(monkeypatch, tmp_path):
    from herro import config

    path = tmp_path / 'settings.json'
    path.write_text('{"speech_model": "retired-model"}', encoding='utf-8')
    monkeypatch.setattr(config, 'SETTINGS_PATH', path)
    assert config.Settings.load().speech_model == 'bark_pro'


def test_int8_selection_bypasses_full_precision_weight_loader(monkeypatch):
    sentinel = object()
    monkeypatch.setattr(BarkRecognizer, '_load_int8', classmethod(lambda cls: sentinel))
    assert BarkRecognizer.load('gpu', quantized=True) is sentinel


def test_int8_model_selection_persists_without_losing_preferences(monkeypatch, tmp_path):
    import json
    from herro import config
    path = tmp_path / 'settings.json'
    path.write_text(json.dumps({'speech_model': 'bark_pro_int8', 'hotkey': '6', 'learn_corrections': True}))
    monkeypatch.setattr(config, 'SETTINGS_PATH', path)
    settings = config.Settings.load()
    assert settings.speech_model == 'bark_pro_int8'
    assert settings.hotkey == '6' and settings.learn_corrections
