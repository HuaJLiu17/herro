[CmdletBinding()]
param([switch]$SkipTests, [switch]$DebugBuild)
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$cargoCommand = Get-Command cargo -ErrorAction SilentlyContinue
$cargoExe = if ($cargoCommand) { $cargoCommand.Source } else { Join-Path ([Environment]::GetFolderPath('UserProfile')) '.cargo\bin\cargo.exe' }
if (-not (Test-Path -LiteralPath $cargoExe)) { throw 'Cargo is missing. Install the pinned stable Rust MSVC toolchain before building.' }
$previousLocation = Get-Location
try {
    Set-Location -LiteralPath $projectRoot
    & $cargoExe fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { throw 'Rust formatting check failed.' }
    & $cargoExe check --workspace --locked
    if ($LASTEXITCODE -ne 0) { throw 'Rust check failed.' }
    & $cargoExe clippy --workspace --all-targets --locked -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'Rust Clippy check failed.' }
    if (-not $SkipTests) {
        & $cargoExe test --workspace --locked
        if ($LASTEXITCODE -ne 0) { throw 'Rust tests failed.' }
    }
    $buildArguments = @('build', '--workspace', '--locked')
    if (-not $DebugBuild) { $buildArguments += '--release' }
    & $cargoExe @buildArguments
    if ($LASTEXITCODE -ne 0) { throw 'Rust native build failed.' }
    $buildMode = if ($DebugBuild) { 'debug' } else { 'release' }
    $binaryPath = Join-Path $projectRoot "target\$buildMode\herro.exe"
    if (-not (Test-Path -LiteralPath $binaryPath)) { throw "Expected executable missing: $binaryPath" }
    Write-Output "Built $binaryPath"
} finally { Set-Location -LiteralPath $previousLocation.Path }
