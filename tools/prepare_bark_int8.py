"""Prepare the local CPU INT8 Bark cache using Herro's pinned PyTorch runtime."""
from pathlib import Path
import os
import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))


def main():
    import torch
    from herro.bark import BarkRecognizer, INT8_DIR, write_int8_manifest
    if 'x86' not in torch.backends.quantized.supported_engines:
        raise RuntimeError('This build needs the x86 CPU quantization backend')
    torch.backends.quantized.engine = 'x86'
    recognizer = BarkRecognizer.load('cpu')
    torch.ao.quantization.quantize_dynamic(
        recognizer.model, {torch.nn.Linear, torch.nn.LSTM}, dtype=torch.qint8, inplace=True)
    INT8_DIR.mkdir(parents=True, exist_ok=True)
    temporary = INT8_DIR / 'state_dict.pt.tmp'
    torch.save(recognizer.model.state_dict(), temporary)
    os.replace(temporary, INT8_DIR / 'state_dict.pt')
    manifest = write_int8_manifest(INT8_DIR)
    print('Bark Pro INT8 prepared locally:', manifest['weights_sha256'])
    print('Select Bark 3.0 Pro INT8 (CPU, lower RAM) in Settings.')


if __name__ == '__main__':
    main()
