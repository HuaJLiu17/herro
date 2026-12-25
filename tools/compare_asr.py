"""Measure selected local speech models' warm latency and transcripts."""
from __future__ import annotations

import argparse
import json
import statistics
import sys
import time
import wave
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from herro.engine import Engine


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--audio', type=Path, default=Path(__file__).with_name('sample.wav'))
    parser.add_argument('--device', choices=['cpu', 'cuda', 'gpu'], default='cpu')
    parser.add_argument('--models', nargs='+', choices=['bark_pro', 'bark_pro_int8', 'whisper_turbo'], default=['bark_pro'])
    parser.add_argument('--runs', type=int, default=5)
    parser.add_argument('--receipt', type=Path)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error('--runs must be at least 1')
    with wave.open(str(args.audio)) as source:
        if source.getsampwidth() != 2:
            parser.error('the benchmark expects 16-bit PCM WAV')
        sr = source.getframerate()
        channels = source.getnchannels()
        audio = np.frombuffer(source.readframes(source.getnframes()), '<i2').astype(np.float32)
    audio = audio.reshape(-1, channels).mean(axis=1) / 32768
    if not audio.size:
        parser.error('the benchmark audio is empty')
    report = {
        'audio_seconds': len(audio) / sr,
        'runs': args.runs,
        'note': 'Latency and transcripts only. No accuracy score without a labeled corpus.',
        'models': [],
    }
    failed = False
    device = 'gpu' if args.device in ('cuda', 'gpu') else 'cpu'
    # Release each engine before loading the next to avoid retaining two large models.
    for key in args.models:
        engine = Engine()
        row = {'requested_model': key}
        try:
            started = time.perf_counter()
            row['backend'] = engine.load(device, key)
            row['load_and_warmup_seconds'] = time.perf_counter() - started
            row['actual_model'] = engine.model_key
            if engine.model_key != key:
                raise RuntimeError(engine.warning or 'the requested model fell back')
            if args.device == 'cuda' and key == 'bark_pro' and '/ CUDA ' not in engine.backend:
                raise RuntimeError('CUDA was requested but Bark loaded on CPU')
            engine.transcribe(audio, sr)  # warm up with the same clip for both models
            timings = []
            for _ in range(args.runs):
                started = time.perf_counter()
                transcript = engine.transcribe(audio, sr)
                timings.append(time.perf_counter() - started)
                if not transcript.strip():
                    raise RuntimeError('the speech sample produced an empty transcript')
            row.update({
                'warm_seconds': timings,
                'median_warm_seconds': statistics.median(timings),
                'audio_seconds_per_compute_second': (len(audio) / sr) / statistics.median(timings),
                'transcript': transcript,
            })
        except Exception as exc:
            row['error'] = str(exc)
            failed = True
        finally:
            del engine
        report['models'].append(row)
    output = json.dumps(report, indent=2)
    print(output)
    if args.receipt:
        args.receipt.write_text(output + '\n', encoding='utf-8')
    return 1 if failed else 0


if __name__ == '__main__':
    raise SystemExit(main())
