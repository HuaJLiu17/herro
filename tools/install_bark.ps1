# Install the publisher's pinned Bark Pro runtime and weights, then verify real inference.
# Run in the Herro project. CPU is appropriate for this PC's AMD GPU.
param([ValidateSet('cpu', 'cuda')][string]$Backend = 'cpu')
$ErrorActionPreference = 'Stop'
$HerroRoot = Split-Path -Parent $PSScriptRoot
$HerroPython = Join-Path $HerroRoot '.venv\Scripts\python.exe'
if (-not (Test-Path -LiteralPath $HerroPython)) {
    throw 'Create the Herro virtual environment first with install.ps1.'
}
Push-Location $HerroRoot
try {
    $BarkDownload = @'
from huggingface_hub import snapshot_download
from herro.bark import MODEL_DIR, MODEL_ID, MODEL_REVISION
snapshot_download(
    MODEL_ID, revision=MODEL_REVISION, local_dir=str(MODEL_DIR),
    allow_patterns=[
        'model.safetensors', 'config.json', 'generation_config.json',
        'processor_config.json', 'preprocessor_config.json',
        'tokenizer.json', 'tokenizer_config.json', 'special_tokens_map.json',
        'runtime/requirements.txt', 'NOTICE', 'LICENSE',
    ],
)
if not (MODEL_DIR / 'runtime' / 'requirements.txt').is_file():
    raise SystemExit('Pinned publisher runtime/requirements.txt is missing; stopping.')
'@
    & $HerroPython -c $BarkDownload
    if ($LASTEXITCODE -ne 0) { throw 'Bark Pro download failed. No model selection was changed.' }
    $BarkTorchIndex = if ($Backend -eq 'cuda') {
        'https://download.pytorch.org/whl/cu128'
    } else {
        'https://download.pytorch.org/whl/cpu'
    }
    & $HerroPython -m pip install 'torch==2.8.0' --index-url $BarkTorchIndex
    if ($LASTEXITCODE -ne 0) { throw 'PyTorch installation failed.' }
    & $HerroPython -m pip install -r (Join-Path $HerroRoot 'models\bark-pro\runtime\requirements.txt')
    if ($LASTEXITCODE -ne 0) { throw 'Publisher runtime dependency installation failed.' }
    & $HerroPython -m pip check
    if ($LASTEXITCODE -ne 0) { throw 'Dependency check failed.' }
    & $HerroPython -B tools\compare_asr.py --device $Backend --receipt bark-local-benchmark.json
    if ($LASTEXITCODE -ne 0) {
        throw 'Bark Pro did not pass local inference. Review bark-local-benchmark.json before switching.'
    }
    Write-Host 'Bark Pro passed real inference. Restart Herro to use its default Bark Pro selection.'
    Write-Host 'Review the measured latency and transcript in bark-local-benchmark.json.'
} finally {
    Pop-Location
}
