#!/usr/bin/env pwsh
<#
.SYNOPSIS
    Build the V2.0 Windows desktop apps (ConiLibrary.exe + ConiReader.exe).

.DESCRIPTION
    Thin compatibility wrapper around scripts\build-v2.ps1. The V2.0 Windows
    installer ships both ConiLibrary.exe and ConiReader.exe from the staging
    layout consumed by installer\ConiLibrary.nsi, so the legacy single-binary
    build has been retired.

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

$buildV2 = Join-Path $PSScriptRoot "build-v2.ps1"
if (-not (Test-Path -LiteralPath $buildV2 -PathType Leaf)) {
    throw "Missing V2 build driver: $buildV2"
}

$choice = if ($SkipInstaller) { "4" } else { "2" }
$ps = Join-Path $env:SystemRoot "System32\WindowsPowerShell\v1.0\powershell.exe"
Write-Host "[build-windows] Delegating to build-v2.ps1 -Choice $choice (target $Target)"
& $ps -NoProfile -ExecutionPolicy Bypass -File $buildV2 -Choice $choice
exit $LASTEXITCODE
