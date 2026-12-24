#!/usr/bin/env pwsh
<#
.SYNOPSIS
    Build the Windows desktop host (ConiLibrary.exe) for x86_64-pc-windows-msvc Release.

.DESCRIPTION
    Compiles the pure-Rust Windows desktop binary with the workspace release
    profile (fat LTO, symbol stripping, panic=abort, one codegen unit) and
    enforces the 15 MB executable size budget from docs/WINDOWS_DESKTOP_SPEC.md.

.EXAMPLE
    ./scripts/build-windows.ps1
    ./scripts/build-windows.ps1 -SizeLimitMb 15
#>
[CmdletBinding()]
param(
    [ValidateSet("x86_64-pc-windows-msvc")]
    [string]$Target = "x86_64-pc-windows-msvc",

    [ValidateRange(1, 1024)]
    [int]$SizeLimitMb = 15,

    [switch]$SkipSizeCheck
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot   = Split-Path -Parent $PSScriptRoot
$RustDir    = Join-Path $RepoRoot "rust-core"
$BinName    = "ConiLibrary"
$ExeName    = "$BinName.exe"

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
Write-Host "[build-windows] Profile   : release (LTO + strip)"
Write-Host "[build-windows] Size limit: <= $SizeLimitMb MB"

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

$size = (Get-Item -LiteralPath $exePath).Length
$sizeMb = "{0:N2}" -f ($size / 1MB)
$limitBytes = [int64]$SizeLimitMb * 1MB

Write-Host ("[build-windows] Built {0} ({1} MB, {2} bytes)" -f $exePath, $sizeMb, $size)
if (-not $SkipSizeCheck -and $size -gt $limitBytes) {
    Write-Error ("[build-windows] {0} is {1} MB ({2} bytes), exceeding the {3} MB release limit." -f $ExeName, $sizeMb, $size, $SizeLimitMb) -ErrorAction Continue
    exit 1
}
if (-not $SkipSizeCheck) {
    Write-Host ("[build-windows] Size check passed: {0} MB <= {1} MB" -f $sizeMb, $SizeLimitMb)
}
Write-Host "[build-windows] Done."
exit 0
