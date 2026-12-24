#!/usr/bin/env pwsh
<#
.SYNOPSIS
    Build the Windows desktop host (ConiLibrary.exe) in Release.

.DESCRIPTION
    Compiles the pure-Rust Windows desktop binary with Cargo's standard release
    profile. No custom LTO, symbol stripping, optimization overrides or size
    limit are applied.

.EXAMPLE
    ./scripts/build-windows.ps1
#>
[CmdletBinding()]
param(
    [ValidateSet("x86_64-pc-windows-msvc")]
    [string]$Target = "x86_64-pc-windows-msvc"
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
Write-Host "[build-windows] Done."
exit 0
