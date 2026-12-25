[CmdletBinding()]
param(
    [string]$Profile = (Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'Herro'),
    [string]$EvidenceDirectory,
    [string]$QualificationReceipt,
    [switch]$Activate,
    [switch]$Launch
)
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$rustExe = Join-Path $projectRoot 'target\release\herro.exe'
$migrationExe = Join-Path $projectRoot 'target\release\herro-migration.exe'
$hookExe = Join-Path $projectRoot 'target\release\herro-hook.exe'
foreach ($requiredFile in @($rustExe, $migrationExe, $hookExe, (Join-Path $projectRoot '.venv\Scripts\python.exe'))) {
    if (-not (Test-Path -LiteralPath $requiredFile -PathType Leaf)) { throw "Required runtime is missing: $requiredFile. Run tools/build_rust.ps1 first." }
}
$profilePath = (Resolve-Path -LiteralPath $Profile).Path
if (-not (Test-Path -LiteralPath (Join-Path $profilePath 'herro.db'))) { throw 'The selected profile has no existing herro.db. Refusing to select a fresh profile during migration.' }
$settingsPath = Join-Path $profilePath 'settings.json'
if (-not (Test-Path -LiteralPath $settingsPath)) { throw 'The selected profile has no settings.json. Resolve the profile before activation.' }
$settings = Get-Content -LiteralPath $settingsPath -Raw | ConvertFrom-Json
if (-not $EvidenceDirectory) {
    $EvidenceDirectory = Join-Path ([Environment]::GetFolderPath('MyDocuments')) ('Codex\Herro Rust\' + (Get-Date -Format 'yyyyMMddTHHmmss'))
}
$runtimeDescription = [ordered]@{
    mode = 'preflight'; project_root = $projectRoot; profile = $profilePath
    rust_executable = $rustExe; profile_will_be_reused = $true
    settings_will_be_rewritten = $false; activation_requested = [bool]$Activate
}
if (-not $Activate) {
    $runtimeDescription | ConvertTo-Json
    Write-Output 'Preflight complete. Activation requires -Activate -QualificationReceipt <passed release receipt>. No launch entries or profile files were changed.'
    return
}
if (-not $QualificationReceipt) { throw '-Activate requires -QualificationReceipt pointing to the passed release qualification JSON.' }
$qualification = Get-Content -LiteralPath $QualificationReceipt -Raw | ConvertFrom-Json
if ($qualification.ok -ne $true -or $qualification.release_qualified -ne $true) { throw 'Qualification receipt must report ok=true and release_qualified=true.' }
if (-not $qualification.project_root -or ([IO.Path]::GetFullPath($qualification.project_root) -ne [IO.Path]::GetFullPath($projectRoot))) { throw 'Qualification receipt must identify this exact project directory.' }
if (-not $qualification.rust_executable_sha256 -or $qualification.rust_executable_sha256 -ne (Get-FileHash -LiteralPath $rustExe -Algorithm SHA256).Hash) { throw 'Qualification receipt does not match the current Rust executable. Qualify this build before activation.' }
if (-not $qualification.hook_executable_sha256 -or $qualification.hook_executable_sha256 -ne (Get-FileHash -LiteralPath $hookExe -Algorithm SHA256).Hash) { throw 'Qualification receipt does not match the current hook executable. Qualify this build before activation.' }
$runningHerro = @(Get-CimInstance Win32_Process | Where-Object {
    $_.Name -in @('herro.exe', 'herro-hook.exe') -or
    ($_.Name -in @('python.exe','pythonw.exe') -and $_.CommandLine -and
        ($_.CommandLine -match '(?i)(Herro\.pyw|(?:-m\s+herro)(?:\s|$|\.ui_client|\.app))'))
})
if ($runningHerro.Count) { throw 'Herro is running. Quit it cleanly before changing launcher ownership; no process was stopped.' }
New-Item -ItemType Directory -Path $EvidenceDirectory -Force | Out-Null
$snapshotDirectory = Join-Path $EvidenceDirectory ('profile-before-activation-' + (Get-Date -Format 'yyyyMMddTHHmmssfff'))
$snapshotText = & $migrationExe backup --profile $profilePath --output $snapshotDirectory
if ($LASTEXITCODE -ne 0) { throw 'Consistent profile backup failed; launch entries were not changed.' }
$snapshotText | Set-Content -LiteralPath (Join-Path $EvidenceDirectory 'snapshot-result.json') -Encoding utf8
$verificationText = & $migrationExe verify --profile $profilePath --baseline $snapshotDirectory
if ($LASTEXITCODE -ne 0) { throw 'Profile comparison failed; launch entries were not changed.' }
$verificationText | Set-Content -LiteralPath (Join-Path $EvidenceDirectory 'profile-verification.json') -Encoding utf8
$startMenuDirectory = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'Microsoft\Windows\Start Menu\Programs'
$shortcutPath = Join-Path $startMenuDirectory 'Herro.lnk'
$shortcutBackup = Join-Path $EvidenceDirectory 'Herro-before-rust.lnk'
$shortcutExisted = Test-Path -LiteralPath $shortcutPath
if ($shortcutExisted) { Copy-Item -LiteralPath $shortcutPath -Destination $shortcutBackup }
$registryPath = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$oldRunValue = (Get-ItemProperty -LiteralPath $registryPath -Name Herro -ErrorAction SilentlyContinue).Herro
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($shortcutPath)
$existingIcon = $shortcut.IconLocation
$rustArguments = '--project-root "' + $projectRoot + '" --profile "' + $profilePath + '"'
$shortcut.TargetPath = $rustExe
$shortcut.Arguments = $rustArguments
$shortcut.WorkingDirectory = $projectRoot
$shortcut.Description = 'Herro - local dictation (Rust core)'
if ($existingIcon) { $shortcut.IconLocation = $existingIcon }
try {
    $shortcut.Save()
    if ($settings.launch_at_login -eq $true) {
        New-Item -Path $registryPath -Force | Out-Null
        Set-ItemProperty -LiteralPath $registryPath -Name Herro -Value ('"' + $rustExe + '" ' + $rustArguments + ' --background')
    } elseif ($null -ne $oldRunValue) {
        Remove-ItemProperty -LiteralPath $registryPath -Name Herro
    }
} catch {
    $activationError = $_
    if ($shortcutExisted) { Copy-Item -LiteralPath $shortcutBackup -Destination $shortcutPath -Force }
    elseif (Test-Path -LiteralPath $shortcutPath) { Remove-Item -LiteralPath $shortcutPath -Force }
    if ($null -ne $oldRunValue) { Set-ItemProperty -LiteralPath $registryPath -Name Herro -Value $oldRunValue }
    elseif ($null -ne (Get-ItemProperty -LiteralPath $registryPath -Name Herro -ErrorAction SilentlyContinue).Herro) { Remove-ItemProperty -LiteralPath $registryPath -Name Herro }
    throw "Activation failed and prior launch entries were restored: $activationError. Consistent profile snapshot retained at $snapshotDirectory"
}
$receipt = [ordered]@{
    ok = $true; activated_utc = [DateTime]::UtcNow.ToString('o'); mode = 'rust'
    project_root = $projectRoot; profile = $profilePath; executable = $rustExe
    arguments = $rustArguments; qualification_receipt = (Resolve-Path -LiteralPath $QualificationReceipt).Path
    snapshot = $snapshotDirectory; shortcut = $shortcutPath; shortcut_backup = $shortcutBackup
    previous_run_value = $oldRunValue; launch_at_login = [bool]$settings.launch_at_login
    profile_settings_rewritten = $false; older_database_restored = $false
}
$receiptPath = Join-Path $EvidenceDirectory 'activation.json'
$receipt | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $receiptPath -Encoding utf8
$receipt | ConvertTo-Json -Depth 6
if ($Launch) { Start-Process -FilePath $rustExe -ArgumentList $rustArguments -WorkingDirectory $projectRoot -WindowStyle Hidden | Out-Null }
