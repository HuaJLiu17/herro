# Optional broad multilingual dictation; uses Herro's existing ONNX dependencies.
$ErrorActionPreference = 'Stop'
$HerroRoot = Split-Path -Parent $PSScriptRoot
$HerroWhisperSetup = @'
import hashlib,json
from pathlib import Path
from huggingface_hub import snapshot_download
repo='onnx-community/whisper-large-v3-turbo'
revision='360ebcde2559d60bb474678be3c1de9ef347d01a'
expected={
 'onnx/encoder_model_int8.onnx':'e44c0d5cfcc6ad283011602a738fa28dfa1ad7f7540c9503205479072a9cc1ef',
 'onnx/decoder_model_merged_int8.onnx':'61481bd3be3a445d5a4b9070e8f8b2c6cc4fbbbbdc9f0e7ed048a132b8b84e0d',
}
patterns=['config.json','generation_config.json','preprocessor_config.json','tokenizer.json',
 'tokenizer_config.json','vocab.json','added_tokens.json','merges.txt','normalizer.json',*expected]
root=Path(snapshot_download(repo,revision=revision,local_dir='models/whisper-turbo',allow_patterns=patterns))
for name,digest in expected.items():
    with (root/name).open('rb') as stream: actual=hashlib.file_digest(stream,'sha256').hexdigest()
    if actual!=digest: raise SystemExit('Whisper checksum mismatch: '+name)
(root/'source.json').write_text(json.dumps({'repo':repo,'revision':revision,'sha256':expected},indent=2),encoding='utf-8')
from herro.whisper import WhisperRecognizer
import wave,numpy as np
model=WhisperRecognizer.load('en')
with wave.open('tools/sample.wav') as wav:
    audio=np.frombuffer(wav.readframes(wav.getnframes()),'<i2').astype(np.float32)/32768
text=model.recognize(audio)
if not text.strip(): raise SystemExit('Whisper produced no transcript')
print(model.backend, text)
'@
Push-Location $HerroRoot
try {
    & '.\.venv\Scripts\python.exe' -X utf8 -B -c $HerroWhisperSetup
    if ($LASTEXITCODE -ne 0) { throw 'Whisper installation or real inference failed.' }
} finally { Pop-Location }
