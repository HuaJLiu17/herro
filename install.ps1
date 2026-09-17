# Sets up Herro: virtual environment, dependencies, speech model, and a Start Menu shortcut.
$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
Set-Location $root

if (-not (Test-Path ".venv")) {
    py -3.12 -m venv .venv
}
& .\.venv\Scripts\python.exe -m pip install --upgrade pip
& .\.venv\Scripts\python.exe -m pip install -r requirements.txt

Write-Host "Downloading Parakeet TDT 0.6B v3 (ONNX) from Hugging Face..."
& .\.venv\Scripts\python.exe -c "import onnx_asr; onnx_asr.load_model('nemo-parakeet-tdt-0.6b-v3'); onnx_asr.load_model('nemo-parakeet-tdt-0.6b-v3', quantization='int8')"

# Icon for the shortcut
& .\.venv\Scripts\python.exe -c @"
import sys; sys.path.insert(0, '.')
from PySide6.QtGui import QGuiApplication
app = QGuiApplication([])
from herro.theme import icon_pixmap
icon_pixmap(256).save('herro.ico')
"@

$shell = New-Object -ComObject WScript.Shell
$lnk = $shell.CreateShortcut("$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Herro.lnk")
$lnk.TargetPath = Join-Path $root ".venv\Scripts\pythonw.exe"
$lnk.Arguments = "`"$(Join-Path $root 'Herro.pyw')`""
$lnk.WorkingDirectory = $root
$lnk.IconLocation = Join-Path $root "herro.ico"
$lnk.Description = "Herro - local push-to-talk dictation"
$lnk.Save()
Write-Host "Done. Start Herro from the Start Menu."
