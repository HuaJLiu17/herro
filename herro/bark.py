"""Local Bark 3.0 Pro inference. Heavy dependencies are imported only on load."""
from __future__ import annotations

from pathlib import Path
import time

import numpy as np

MODEL_ID = "ConwayResearch/Underdog-Bark-3.0-Pro"
MODEL_REVISION = "4b5c51e04aa8d16dda9ecdff71bc29f7360149e4"
MODEL_DIR = Path(__file__).resolve().parent.parent / "models" / "bark-pro"
INT8_DIR = MODEL_DIR.with_name("bark-pro-int8")
INT8_SCHEME = "dynamic-qint8-linear-lstm-x86-v1"
SAMPLE_RATE = 16_000
LEADING_SILENCE = SAMPLE_RATE // 4


def _int8_linear_placeholder(torch, source):
    """Allocate only the placeholder; strict saved-state restoration follows."""
    replacement = torch.ao.nn.quantized.dynamic.Linear(
        1, 1, source.bias is not None, dtype=torch.qint8)
    replacement.in_features = source.in_features
    replacement.out_features = source.out_features
    return replacement


class BarkRecognizer:
    """Keep the processor and model warm; microphone audio never goes to a service."""

    def __init__(self, model, processor, torch, device: str, dtype, backend: str):
        self.model = model
        self.processor = processor
        self.torch = torch
        self.device = device
        self.dtype = dtype
        self.backend = backend

    @classmethod
    def load(cls, device: str, *, profile=None, quantized=False) -> "BarkRecognizer":
        if quantized:
            return cls._load_int8()
        # Model acquisition is explicit in install_bark.ps1, never in dictation or UI startup.
        if not (MODEL_DIR / "model.safetensors").is_file():
            raise RuntimeError("Bark Pro is not installed; run tools/install_bark.ps1")
        def mark(stage, started):
            if profile is not None:
                profile(stage, started, time.perf_counter_ns(), time.process_time_ns())

        started = (time.perf_counter_ns(), time.process_time_ns())
        try:
            import torch
            mark("torch_import", started)
            started = (time.perf_counter_ns(), time.process_time_ns())
            from transformers import ParakeetProcessor, ParakeetForTDT
            mark("transformers_classes_import", started)
        except ImportError as exc:
            raise RuntimeError("Bark Pro dependencies are missing; run tools/install_bark.ps1") from exc

        use_cuda = device == "gpu" and torch.cuda.is_available()
        runtime_device = "cuda" if use_cuda else "cpu"
        # CPU float32 also works on PCs with AMD/Intel GPUs. Do not send them to CUDA.
        dtype = torch.bfloat16 if use_cuda and torch.cuda.is_bf16_supported() else torch.float32
        precision = "BF16" if dtype == torch.bfloat16 else "FP32"
        started = (time.perf_counter_ns(), time.process_time_ns())
        # The pinned Bark checkpoint declares this exact processor class. Avoid
        # importing AutoProcessor's unrelated image/video discovery registries.
        processor = ParakeetProcessor.from_pretrained(
            str(MODEL_DIR), local_files_only=True, trust_remote_code=False,
        )
        mark("processor_load", started)
        started = (time.perf_counter_ns(), time.process_time_ns())
        model = ParakeetForTDT.from_pretrained(
            str(MODEL_DIR), dtype=dtype, local_files_only=True, trust_remote_code=False,
        )
        mark("weights_load", started)
        started = (time.perf_counter_ns(), time.process_time_ns())
        model = model.to(runtime_device)
        mark("device_transfer", started)
        started = (time.perf_counter_ns(), time.process_time_ns())
        model = model.eval()
        mark("eval_mode", started)
        backend = f"Bark 3.0 Pro / {runtime_device.upper()} {precision}"
        if device == "gpu" and not use_cuda:
            backend += " (CUDA unavailable)"
        return cls(model, processor, torch, runtime_device, dtype, backend)

    @classmethod
    def _load_int8(cls):
        """Load only saved INT8 weights; never materialize the full FP32 model."""
        import gc
        import json
        import torch
        import transformers
        from transformers import ParakeetTDTConfig, ParakeetForTDT, ParakeetProcessor, GenerationConfig
        from transformers.models.parakeet.modeling_parakeet import ParakeetEncoderRelPositionalEncoding

        manifest_path = INT8_DIR / 'manifest.json'
        if not manifest_path.is_file():
            raise RuntimeError('Bark Pro INT8 is not prepared; run tools/prepare_bark_int8.py')
        manifest = json.loads(manifest_path.read_text(encoding='utf-8'))
        expected = {'schema': 1, 'model_id': MODEL_ID, 'revision': MODEL_REVISION,
                    'scheme': INT8_SCHEME, 'torch': torch.__version__,
                    'transformers': transformers.__version__}
        if any(manifest.get(key) != value for key, value in expected.items()):
            raise RuntimeError('Bark Pro INT8 cache does not match this runtime; rebuild it')
        if 'x86' not in torch.backends.quantized.supported_engines:
            raise RuntimeError('Bark Pro INT8 requires the x86 CPU quantization backend')
        torch.backends.quantized.engine = 'x86'
        weights = INT8_DIR / 'state_dict.pt'
        if file_sha256(weights) != manifest.get('weights_sha256'):
            raise RuntimeError('Bark Pro INT8 weight verification failed; rebuild the cache')
        for name, digest in manifest['config_sha256'].items():
            if name not in ('config.json', 'generation_config.json') or file_sha256(MODEL_DIR / name) != digest:
                raise RuntimeError('Bark Pro configuration changed; rebuild the INT8 cache')
        config = ParakeetTDTConfig.from_pretrained(str(MODEL_DIR), local_files_only=True, trust_remote_code=False)
        with torch.device('meta'):
            model = ParakeetForTDT(config)

        def replace(parent):
            for name, child in list(parent.named_children()):
                if isinstance(child, torch.nn.Linear):
                    # Every placeholder is replaced by the verified state below.
                    # Packing a full-size throwaway matrix here duplicates the
                    # actual restoration work for every linear layer. Keep the
                    # same public module/metadata with a constant-size placeholder.
                    replacement = _int8_linear_placeholder(torch, child)
                    setattr(parent, name, replacement)
                elif isinstance(child, torch.nn.LSTM):
                    replacement = torch.ao.nn.quantized.dynamic.LSTM(
                        child.input_size, child.hidden_size, child.num_layers, child.bias,
                        child.batch_first, child.dropout, child.bidirectional, dtype=torch.qint8)
                    setattr(parent, name, replacement)
                else:
                    replace(child)
        replace(model)
        # This locally generated, hash-verified state contains PyTorch's packed
        # LSTM ScriptObjects. Keep the exception scoped and weights_only enabled.
        with torch.serialization.safe_globals([torch.ScriptObject]):
            state = torch.load(weights, map_location='cpu', weights_only=True, mmap=True)
        model.load_state_dict(state, strict=True, assign=True)
        del state
        # The positional-frequency buffer is intentionally absent from state_dict.
        for module in model.modules():
            if isinstance(module, ParakeetEncoderRelPositionalEncoding):
                module.inv_freq = module.compute_default_relative_positional_parameters(config.encoder_config)
        if any(tensor.is_meta for tensor in list(model.parameters()) + list(model.buffers())):
            raise RuntimeError('Bark Pro INT8 architecture has uninitialized tensors')
        model.generation_config = GenerationConfig.from_pretrained(str(MODEL_DIR), local_files_only=True)
        model.eval()
        processor = ParakeetProcessor.from_pretrained(str(MODEL_DIR), local_files_only=True, trust_remote_code=False)
        gc.collect()
        return cls(model, processor, torch, 'cpu', torch.float32, 'Bark 3.0 Pro / CPU INT8 (lower RAM)')

    def recognize(self, audio: np.ndarray) -> str:
        audio = np.asarray(audio, dtype=np.float32)
        if audio.ndim != 1:
            raise ValueError("Bark expects mono audio")
        if not audio.size:
            return ""
        # The publisher's evaluated frontend adds 0.25 seconds before every input.
        padded = np.concatenate((np.zeros(LEADING_SILENCE, np.float32), audio))
        inputs = self.processor(padded, sampling_rate=SAMPLE_RATE, return_tensors="pt")
        inputs = inputs.to(self.device, self.dtype)
        with self.torch.inference_mode():
            output = self.model.generate(**inputs)
        ids = output.sequences if hasattr(output, "sequences") else output
        return self.processor.batch_decode(ids, skip_special_tokens=True)[0].strip()


def file_sha256(path):
    import hashlib
    with Path(path).open('rb') as source:
        return hashlib.file_digest(source, 'sha256').hexdigest()


def write_int8_manifest(directory):
    """Commit metadata last, after the explicit preparation tool writes weights."""
    import json
    import os
    import torch
    import transformers
    directory = Path(directory)
    manifest = {'schema': 1, 'model_id': MODEL_ID, 'revision': MODEL_REVISION,
                'scheme': INT8_SCHEME, 'torch': torch.__version__, 'transformers': transformers.__version__,
                'weights_sha256': file_sha256(directory / 'state_dict.pt'),
                'source_weights_sha256': file_sha256(MODEL_DIR / 'model.safetensors'),
                'config_sha256': {name: file_sha256(MODEL_DIR / name) for name in ('config.json', 'generation_config.json')}}
    temporary = directory / 'manifest.json.tmp'
    temporary.write_text(json.dumps(manifest, indent=2), encoding='utf-8')
    os.replace(temporary, directory / 'manifest.json')
    return manifest
