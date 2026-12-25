# Show recent Herro crashes: Windows' crash records plus Herro's own crash dump and log.
# Usage: powershell -ExecutionPolicy Bypass -File tools\crash_report.ps1 [-Days 3]
param([int]$Days = 3)

$data = Join-Path $env:APPDATA 'Herro'
Write-Host "== Windows crash records for Python/Herro (last $Days days)" -ForegroundColor Cyan
$events = Get-WinEvent -FilterHashtable @{ LogName = 'Application'; Id = 1000; StartTime = (Get-Date).AddDays(-$Days) } -ErrorAction SilentlyContinue |
    Where-Object {
        $_.Message -match 'pythonw?\.exe' -and
        $_.Message -notmatch 'Faulting application path: [^\r\n]*(?:Epic Games|UE_|Blender|Houdini)'
    }
if (-not $events) { Write-Host 'none' }
foreach ($e in $events) {
    $m = $e.Message
    $module = [regex]::Match($m, 'Faulting module name: ([^,\r\n]+)').Groups[1].Value
    $code = [regex]::Match($m, 'Exception code: (\S+)').Groups[1].Value
    $start = [regex]::Match($m, 'Faulting application start time: 0x(\S+)').Groups[1].Value
    $started = if ($start) { [DateTime]::FromFileTime([Convert]::ToInt64($start, 16)).ToString('MM-dd HH:mm:ss') } else { '?' }
    '{0}  (started {1})  {2}  {3}' -f $e.TimeCreated.ToString('MM-dd HH:mm:ss'), $started, $module, $code
}

Write-Host "`n== Fatal errors in $data\crash.log (stack of the crashing thread)" -ForegroundColor Cyan
$crash = Join-Path $data 'crash.log'
if (Test-Path $crash) {
    $lines = Get-Content $crash
    $header = ''
    for ($i = 0; $i -lt $lines.Count; $i++) {
        if ($lines[$i] -like '=== Herro pid*') { $header = $lines[$i] }
        # First-chance COM exceptions (codes 0x8001....) are handled by Windows and are not crashes.
        if ($lines[$i] -like 'Current thread*') {
            $header
            $lines[$i..([Math]::Min($i + 8, $lines.Count - 1))] | ForEach-Object { "    $_" }
        }
    }
} else { Write-Host 'no crash.log yet' }

Write-Host "`n== Errors and last lines of $data\herro.log" -ForegroundColor Cyan
$log = Join-Path $data 'herro.log'
if (Test-Path $log) {
    Select-String -Path $log -Pattern 'ERROR|CRITICAL|Traceback' | Select-Object -Last 10 | ForEach-Object { $_.Line }
    Get-Content $log -Tail 5 -Encoding UTF8
}
