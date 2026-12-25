"""Offline, user-owned speech corpus and matched recognition/editing measurements."""
import json
from pathlib import Path
import re
import statistics
import time
import wave
import numpy as np


def error_rate(reference, hypothesis):
    tokens = lambda value: re.findall(r"\w+", value.casefold())
    a, b = tokens(reference), tokens(hypothesis)
    row = list(range(len(b) + 1))
    for i, left in enumerate(a, 1):
        next_row = [i]
        for j, right in enumerate(b, 1):
            next_row.append(min(next_row[-1] + 1, row[j] + 1, row[j-1] + (left != right)))
        row = next_row
    return row[-1] / max(1, len(a))


def read_wav(path):
    with wave.open(str(path)) as wav:
        if wav.getsampwidth() != 2:
            raise ValueError('Use PCM 16-bit WAV audio')
        clip = np.frombuffer(wav.readframes(wav.getnframes()), dtype='<i2').astype(np.float32) / 32768
        if wav.getnchannels() > 1:
            clip = clip.reshape(-1, wav.getnchannels()).mean(axis=1)
        return clip, wav.getframerate()


def run_comparison(manifest, *, models=('bark_pro',), settings=None, progress=lambda text: None):
    from .config import Settings
    from .engine import Engine
    from .store import Store
    from .writing import WritingEngine, WritingContext
    from .app_context import classify, vocabulary_scope
    from .config import DB_PATH
    settings = settings or Settings.load()
    path = Path(manifest)
    data = json.loads(path.read_text(encoding='utf-8'))
    cases = data['cases']
    if not cases or any(not c.get('expected', '').strip() for c in cases):
        raise ValueError('Add audio and its intended text before comparing')
    writer, store, engine = WritingEngine(), Store(DB_PATH), Engine()
    report = {'note': 'Local corpus comparison. Synthetic recordings are not a personal voice benchmark.',
              'corpus': str(path), 'cases': len(cases), 'results': [], 'summary': {}}
    try:
        for model in models:
            progress(f'Loading {model}…')
            backend = engine.load(settings.device, model, settings.speech_language)
            if engine.model_key != model:
                raise RuntimeError(f'{model} fell back to {engine.model_key}; comparison stopped')
            for index, case in enumerate(cases):
                progress(f'{model}: {index+1}/{len(cases)}')
                audio, sr = read_wav(path.parent / case['audio'])
                tick = time.perf_counter()
                raw = engine.transcribe(audio, sr)
                recognition_seconds = time.perf_counter() - tick
                site, category = classify(case.get('app', ''), case.get('title', ''))
                context = WritingContext(app=case.get('app', ''), title=case.get('title', ''),
                    before=case.get('context', ''), site=site, category=category)
                result = writer.process(raw, settings, store.dictionary_for(vocabulary_scope(context)), store.snippets(), context)
                row = {'id': case['id'], 'model': model, 'backend': backend, 'voice_source': case.get('voice_source', 'user'),
                       'raw': raw, 'edited': result.text, 'raw_word_error_rate': error_rate(case.get('reference') or case['expected'], raw),
                       'edited_word_error_rate': error_rate(case['expected'], result.text), 'warning': result.warning,
                       'recognition_seconds': recognition_seconds, 'editing_seconds': result.seconds,
                       'total_seconds': time.perf_counter() - tick}
                report['results'].append(row)
            rows = [r for r in report['results'] if r['model'] == model]
            report['summary'][model] = {'raw_mean_word_error_rate': statistics.mean(r['raw_word_error_rate'] for r in rows),
                'edited_mean_word_error_rate': statistics.mean(r['edited_word_error_rate'] for r in rows),
                'median_seconds': statistics.median(r['total_seconds'] for r in rows)}
    finally:
        store.close()
    return report
