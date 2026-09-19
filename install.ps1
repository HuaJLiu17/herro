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

# Icon for the shortcut. Windows caches shortcut icons by file path, so the copy the shortcuts
# point at is named after the icon's contents: a recolored icon gets a new name and shows up at once.
& .\.venv\Scripts\python.exe -c @"
import sys; sys.path.insert(0, '.')
from PySide6.QtGui import QGuiApplication
app = QGuiApplication([])
from herro.theme import write_ico
write_ico('herro.ico')
"@
$iconHash = (Get-FileHash (Join-Path $root 'herro.ico') -Algorithm MD5).Hash.Substring(0, 8).ToLower()
$iconDir = Join-Path $root 'icons'
New-Item -ItemType Directory -Force $iconDir | Out-Null
$iconPath = Join-Path $iconDir "herro-$iconHash.ico"
Copy-Item (Join-Path $root 'herro.ico') $iconPath -Force
Get-ChildItem $iconDir -Filter 'herro-*.ico' | Where-Object { $_.FullName -ne $iconPath } | Remove-Item -Force

$shell = New-Object -ComObject WScript.Shell
$lnk = $shell.CreateShortcut("$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Herro.lnk")
$lnk.TargetPath = Join-Path $root ".venv\Scripts\pythonw.exe"
$lnk.Arguments = "`"$(Join-Path $root 'Herro.pyw')`""
$lnk.WorkingDirectory = $root
$lnk.IconLocation = "$iconPath,0"
$lnk.Description = "Herro - local push-to-talk dictation"
$lnk.Save()

# Match the app's taskbar identity (set in herro/app.py) so pinned Herro shows Herro's icon.
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class HerroShortcut {
    [ComImport, Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IPropertyStore {
        int GetCount(out uint c); int GetAt(uint i, out PropertyKey k); int GetValue(ref PropertyKey k, out PropVariant v);
        int SetValue(ref PropertyKey k, ref PropVariant v); int Commit();
    }
    [StructLayout(LayoutKind.Sequential, Pack = 4)]
    public struct PropertyKey { public Guid fmtid; public uint pid; }
    [StructLayout(LayoutKind.Explicit)]
    public struct PropVariant { [FieldOffset(0)] public ushort vt; [FieldOffset(8)] public IntPtr p; }
    [DllImport("shell32.dll")]
    static extern int SHGetPropertyStoreFromParsingName([MarshalAs(UnmanagedType.LPWStr)] string path, IntPtr bc, int flags, ref Guid iid, out IPropertyStore store);
    public static void SetAppId(string path, string appId) {
        Guid iid = typeof(IPropertyStore).GUID;
        IPropertyStore store;
        Marshal.ThrowExceptionForHR(SHGetPropertyStoreFromParsingName(path, IntPtr.Zero, 2 /* GPS_READWRITE */, ref iid, out store));
        var key = new PropertyKey { fmtid = new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3"), pid = 5 };
        var value = new PropVariant { vt = 31 /* VT_LPWSTR */, p = Marshal.StringToCoTaskMemUni(appId) };
        try { Marshal.ThrowExceptionForHR(store.SetValue(ref key, ref value)); Marshal.ThrowExceptionForHR(store.Commit()); }
        finally { Marshal.FreeCoTaskMem(value.p); Marshal.ReleaseComObject(store); }
    }
}
"@
[HerroShortcut]::SetAppId($lnk.FullName, "Herro.Dictation")
Write-Host "Done. Start Herro from the Start Menu."
