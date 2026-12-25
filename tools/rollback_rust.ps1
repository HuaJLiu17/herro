[CmdletBinding()]
param(
    [string]$Profile = (Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'Herro'),
    [string]$EvidenceDirectory,
    [switch]$Activate,
    [switch]$Launch
)
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$profilePath = (Resolve-Path -LiteralPath $Profile).Path
$pythonwExe = Join-Path $projectRoot '.venv\Scripts\pythonw.exe'
$launcher = Join-Path $projectRoot 'Herro.pyw'
foreach ($requiredFile in @($pythonwExe, $launcher, (Join-Path $profilePath 'herro.db'), (Join-Path $profilePath 'settings.json'))) {
    if (-not (Test-Path -LiteralPath $requiredFile -PathType Leaf)) { throw "Rollback prerequisite is missing: $requiredFile" }
}
if (-not $Activate) {
    [ordered]@{ mode='legacy-preflight'; profile=$profilePath; executable=$pythonwExe; current_database_preserved=$true; activation_requested=$false } | ConvertTo-Json
    Write-Output 'Use -Activate to change launch entries. Rollback never restores an older database over newer history.'
    return
}
$runningHerro = @(Get-CimInstance Win32_Process | Where-Object {
    $_.Name -in @('herro.exe','herro-hook.exe') -or
    ($_.Name -in @('python.exe','pythonw.exe') -and $_.CommandLine -and $_.CommandLine -match '(?i)(Herro\.pyw|(?:-m\s+herro)(?:\s|$|\.ui_client|\.app))')
})
if ($runningHerro.Count) { throw 'Quit Herro cleanly before changing launch mode; no processes were stopped.' }
$settings = Get-Content -LiteralPath (Join-Path $profilePath 'settings.json') -Raw | ConvertFrom-Json
$migrationExe = Join-Path $projectRoot 'target\release\herro-migration.exe'
if (-not (Test-Path -LiteralPath $migrationExe)) { throw 'Retain the migration executable so rollback can snapshot the current profile safely.' }
if (-not $EvidenceDirectory) { $EvidenceDirectory = Join-Path ([Environment]::GetFolderPath('MyDocuments')) ('Codex\Herro Rust Rollback\' + (Get-Date -Format 'yyyyMMddTHHmmss')) }
New-Item -ItemType Directory -Path $EvidenceDirectory -Force | Out-Null
$snapshot = Join-Path $EvidenceDirectory ('current-profile-' + (Get-Date -Format 'yyyyMMddTHHmmssfff'))
& $migrationExe backup --profile $profilePath --output $snapshot
if ($LASTEXITCODE -ne 0) { throw 'Current profile backup failed; launch entries were not changed.' }
$shortcutPath = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'Microsoft\Windows\Start Menu\Programs\Herro.lnk'
if (Test-Path -LiteralPath $shortcutPath) { Copy-Item -LiteralPath $shortcutPath -Destination (Join-Path $EvidenceDirectory 'Herro-before-rollback.lnk') }
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($shortcutPath)
$existingIcon = $shortcut.IconLocation
$legacyArguments = '"' + $launcher + '" --legacy --profile "' + $profilePath + '"'
$shortcut.TargetPath = $pythonwExe
$shortcut.Arguments = $legacyArguments
$shortcut.WorkingDirectory = $projectRoot
$shortcut.Description = 'Herro - local dictation (compatible legacy core)'
if ($existingIcon) { $shortcut.IconLocation = $existingIcon }
$shortcut.Save()
$registryPath = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
if ($settings.launch_at_login -eq $true) {
    New-Item -Path $registryPath -Force | Out-Null
    Set-ItemProperty -LiteralPath $registryPath -Name Herro -Value ('"' + $pythonwExe + '" ' + $legacyArguments + ' --background')
} elseif ($null -ne (Get-ItemProperty -LiteralPath $registryPath -Name Herro -ErrorAction SilentlyContinue).Herro) {
    Remove-ItemProperty -LiteralPath $registryPath -Name Herro
}
$receipt = [ordered]@{ ok=$true; mode='legacy'; changed_utc=[DateTime]::UtcNow.ToString('o'); project_root=$projectRoot; profile=$profilePath; current_profile_snapshot=$snapshot; older_database_restored=$false; profile_settings_rewritten=$false; newer_history_preserved=$true }
$receipt | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $EvidenceDirectory 'rollback.json') -Encoding utf8
$receipt | ConvertTo-Json
if ($Launch) { Start-Process -FilePath $pythonwExe -ArgumentList $legacyArguments -WorkingDirectory $projectRoot -WindowStyle Hidden | Out-Null }
