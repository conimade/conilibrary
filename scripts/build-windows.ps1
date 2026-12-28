#!/usr/bin/env pwsh
<#
.SYNOPSIS
    Build the Windows desktop host (ConiLibrary.exe) in Release.

.DESCRIPTION
    Compiles the pure-Rust Windows desktop binary with Cargo's standard release
    profile. No custom LTO, symbol stripping, optimization overrides or size
    limit are applied. Unless -SkipInstaller is passed, packages the built
    executable into dist\ConiLibrary-Setup-<version>.exe with NSIS.

.EXAMPLE
    ./scripts/build-windows.ps1
    ./scripts/build-windows.ps1 -SkipInstaller
#>
[CmdletBinding()]
param(
    [ValidateSet("x86_64-pc-windows-msvc")]
    [string]$Target = "x86_64-pc-windows-msvc",

    [switch]$SkipInstaller
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
$RustDir  = Join-Path $RepoRoot "rust-core"
$BinName  = "ConiLibrary"
$ExeName  = "$BinName.exe"

function Invoke-Native {
    param([string]$FilePath, [string[]]$Arguments)
    $prev = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        & $FilePath @Arguments | ForEach-Object { Write-Host $_ }
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prev
    }
    return $code
}

function Find-Makensis {
    $candidates = @()
    if ($env:NSIS_MAKENSIS) { $candidates += $env:NSIS_MAKENSIS }
    $cmd = Get-Command makensis.exe -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($cmd -and $cmd.Source) { $candidates += $cmd.Source }
    $candidates += "D:\soft\NSIS\makensis.exe"
    $candidates += "C:\Program Files (x86)\NSIS\makensis.exe"
    $candidates += "C:\Program Files\NSIS\makensis.exe"
    $candidates += (Join-Path $env:LOCALAPPDATA "Programs\NSIS\makensis.exe")
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Leaf)) { return $candidate }
    }
    return $null
}

function Get-AppVersion {
    $cargoToml = Join-Path $RepoRoot "rust-core\Cargo.toml"
    if (Test-Path -LiteralPath $cargoToml) {
        $text = [System.IO.File]::ReadAllText($cargoToml)
        if ($text -match '(?ms)\[workspace\.package\].*?version\s*=\s*"([^"]+)"') {
            return $Matches[1]
        }
    }
    return "0.1.0"
}

Write-Host "[build-windows] Repo root : $RepoRoot"
Write-Host "[build-windows] Target    : $Target"
Write-Host "[build-windows] Profile   : release"

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "cargo not found in PATH. Install the Rust toolchain first."
}

if (Get-Command rustup -ErrorAction SilentlyContinue) {
    $installedRaw = & rustup target list --installed 2>$null
    $installed = @($installedRaw | ForEach-Object { "$_".Trim() })
    if ($installed -notcontains $Target) {
        Write-Host "[build-windows] Installing Rust target $Target ..."
        $addCode = Invoke-Native "rustup" @("target", "add", $Target)
        if ($addCode -ne 0) { throw "Failed to install Rust target: $Target" }
    }
}

Push-Location -LiteralPath $RustDir
try {
    $cargoArgs = @(
        "build",
        "--release",
        "--target", $Target,
        "-p", "vplib-desktop",
        "--bin", $BinName
    )
    Write-Host "[build-windows] Running: cargo $($cargoArgs -join ' ')"
    $buildCode = Invoke-Native "cargo" $cargoArgs
    if ($buildCode -ne 0) { throw "cargo build failed with exit code $buildCode" }
} finally {
    Pop-Location
}

$exePath = Join-Path $RustDir "target\$Target\release\$ExeName"
if (-not (Test-Path -LiteralPath $exePath -PathType Leaf)) {
    throw "Expected artifact not found: $exePath"
}

Write-Host "[build-windows] Built $exePath"

# T53: place the classifier model files next to the executable so the desktop
# importer can locate `<exe_dir>\models` at runtime.
$modelsSource = Join-Path $RepoRoot "assets\models"
$runtimeDir = Split-Path -Parent $exePath
$modelsDest = Join-Path $runtimeDir "models"
New-Item -ItemType Directory -Path $modelsDest -Force | Out-Null
foreach ($modelFile in @("model_quantized.onnx", "tokenizer.json", "SHA256SUMS.txt")) {
    $sourcePath = Join-Path $modelsSource $modelFile
    if (-not (Test-Path -LiteralPath $sourcePath -PathType Leaf)) {
        throw "Classifier model asset not found: $sourcePath (run scripts/fetch_classifier_model.ps1 first)"
    }
    Copy-Item -LiteralPath $sourcePath -Destination (Join-Path $modelsDest $modelFile) -Force
}
Write-Host "[build-windows] Staged classifier models in $modelsDest"

if (-not $SkipInstaller) {
    $makensis = Find-Makensis
    if (-not $makensis) {
        throw "makensis.exe not found. Install NSIS or set NSIS_MAKENSIS to its full path."
    }
    $nsiScript = Join-Path $RepoRoot "installer\ConiLibrary.nsi"
    if (-not (Test-Path -LiteralPath $nsiScript -PathType Leaf)) {
        throw "NSIS script not found: $nsiScript"
    }
    $version = Get-AppVersion
    $distDir = Join-Path $RepoRoot "dist"
    New-Item -ItemType Directory -Path $distDir -Force | Out-Null
    Write-Host "[build-windows] Packaging NSIS installer (version $version) with $makensis ..."
    $nsisCode = Invoke-Native $makensis @("/DAPP_VERSION=$version", $nsiScript)
    if ($nsisCode -ne 0) { throw "makensis failed with exit code $nsisCode" }
    $installerPath = Join-Path $distDir "ConiLibrary-Setup-$version.exe"
    if (-not (Test-Path -LiteralPath $installerPath -PathType Leaf)) {
        throw "Expected NSIS installer not found: $installerPath"
    }
    Write-Host "[build-windows] Built $installerPath"
}

Write-Host "[build-windows] Done."
exit 0
