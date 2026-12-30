#!/usr/bin/env pwsh
<#
.SYNOPSIS
    ConiLibrary & ConiReader V2.0 build driver.

.DESCRIPTION
    Choice:
      1 = 全部 (Windows V2.0 + Android V2.0)
      2 = Windows 完整安装包 (库 + 阅读器 + NSIS 三组件)
      3 = Android 双 APK
      4 = 仅 Windows 图书馆 (ConiLibrary.exe)
      5 = 仅 Windows 阅读器 (ConiReader.exe)

    Windows staging layout (consumed by installer\ConiLibrary.nsi):
      dist\staging\common\assets\* (including assets\fonts\*)
      dist\staging\library\ConiLibrary.exe + models\*
      dist\staging\reader\ConiReader.exe
#>
[CmdletBinding()]
param(
    [ValidateSet("1", "2", "3", "4", "5")]
    [string]$Choice = "2"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
$RustDir = Join-Path $RepoRoot "rust-core"
$DistDir = Join-Path $RepoRoot "dist"
$StagingDir = Join-Path $DistDir "staging"

function Invoke-Native {
    param([string]$FilePath, [string[]]$Arguments, [string]$WorkingDirectory = $RepoRoot)
    $prev = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        Push-Location -LiteralPath $WorkingDirectory
        try {
            & $FilePath @Arguments | ForEach-Object { Write-Host $_ }
            $code = $LASTEXITCODE
        } finally {
            Pop-Location
        }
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

function Build-WindowsLibrary {
    $code = Invoke-Native "cargo" @("build", "--release", "-p", "vplib-desktop-lib") $RustDir
    if ($code -ne 0) { throw "cargo build -p vplib-desktop-lib failed ($code)" }
    $exe = Join-Path $RustDir "target\release\ConiLibrary.exe"
    if (-not (Test-Path -LiteralPath $exe)) { throw "Missing built binary: $exe" }
    $dest = Join-Path $StagingDir "library"
    New-Item -ItemType Directory -Path $dest -Force | Out-Null
    Copy-Item -LiteralPath $exe -Destination (Join-Path $dest "ConiLibrary.exe") -Force
    $modelsSource = Join-Path $RepoRoot "assets\models"
    $modelsDest = Join-Path $dest "models"
    New-Item -ItemType Directory -Path $modelsDest -Force | Out-Null
    if (Test-Path -LiteralPath $modelsSource) {
        Copy-Item -Path (Join-Path $modelsSource "*") -Destination $modelsDest -Recurse -Force
    }
    Write-Host "[build-v2] Staged library -> $dest"
}

function Build-WindowsReader {
    $code = Invoke-Native "cargo" @("build", "--release", "-p", "vplib-desktop-reader") $RustDir
    if ($code -ne 0) { throw "cargo build -p vplib-desktop-reader failed ($code)" }
    $exe = Join-Path $RustDir "target\release\ConiReader.exe"
    if (-not (Test-Path -LiteralPath $exe)) { throw "Missing built binary: $exe" }
    $dest = Join-Path $StagingDir "reader"
    New-Item -ItemType Directory -Path $dest -Force | Out-Null
    Copy-Item -LiteralPath $exe -Destination (Join-Path $dest "ConiReader.exe") -Force
    Write-Host "[build-v2] Staged reader -> $dest"
}

function Stage-CommonAssets {
    $dest = Join-Path $StagingDir "common\assets"
    New-Item -ItemType Directory -Path $dest -Force | Out-Null
    $assetsSource = Join-Path $RepoRoot "assets"
    if (Test-Path -LiteralPath $assetsSource) {
        Copy-Item -Path (Join-Path $assetsSource "*") -Destination $dest -Recurse -Force
    } else {
        # NSIS File /r requires at least one file under assets.
        New-Item -ItemType File -Path (Join-Path $dest "README.txt") -Force | Out-Null
    }
    $fontsSource = Join-Path $RepoRoot "fonts"
    if (-not (Test-Path -LiteralPath $fontsSource -PathType Container)) {
        throw "Missing bundled fonts directory: $fontsSource"
    }
    $fontsDest = Join-Path $dest "fonts"
    New-Item -ItemType Directory -Path $fontsDest -Force | Out-Null
    Copy-Item -Path (Join-Path $fontsSource "*") -Destination $fontsDest -Recurse -Force
    Write-Host "[build-v2] Staged common assets (including fonts) -> $dest"
}

function Build-NsisInstaller {
    $makensis = Find-Makensis
    if (-not $makensis) {
        throw "makensis.exe not found. Install NSIS (winget install NSIS.NSIS) or set NSIS_MAKENSIS."
    }
    $nsi = Join-Path $RepoRoot "installer\ConiLibrary.nsi"
    New-Item -ItemType Directory -Path $DistDir -Force | Out-Null
    $code = Invoke-Native $makensis @("/DAPP_VERSION=2.0.0", $nsi) $RepoRoot
    if ($code -ne 0) { throw "makensis failed ($code)" }
    $installer = Join-Path $DistDir "ConiLibrary-V2.0-Setup.exe"
    if (-not (Test-Path -LiteralPath $installer)) { throw "Expected installer missing: $installer" }
    Write-Host "[build-v2] Installer -> $installer"
}

function Build-Android {
    $libSo = Join-Path $RepoRoot "app-library\src\main\jniLibs\arm64-v8a\libvplib_library.so"
    $readerSo = Join-Path $RepoRoot "app-reader\src\main\jniLibs\arm64-v8a\libvplib_reader.so"
    if (-not (Test-Path -LiteralPath $libSo) -or -not (Test-Path -LiteralPath $readerSo)) {
        $rustScript = Join-Path $PSScriptRoot "build-rust.ps1"
        $rustCode = Invoke-Native "powershell" @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", $rustScript, "-Component", "all") $RepoRoot
        if ($rustCode -ne 0) { throw "Android Rust build failed ($rustCode)" }
    }
    $gradlew = Join-Path $RepoRoot "gradlew.bat"
    $code = Invoke-Native $gradlew @(":app-library:assembleDebug", ":app-reader:assembleDebug") $RepoRoot
    if ($code -ne 0) { throw "Android Gradle build failed ($code)" }
}

Write-Host "[build-v2] Repo root: $RepoRoot"
Write-Host "[build-v2] Choice   : $Choice"

switch ($Choice) {
    "1" {
        Build-WindowsLibrary
        Build-WindowsReader
        Stage-CommonAssets
        Build-NsisInstaller
        Build-Android
    }
    "2" {
        Build-WindowsLibrary
        Build-WindowsReader
        Stage-CommonAssets
        Build-NsisInstaller
    }
    "3" { Build-Android }
    "4" {
        Build-WindowsLibrary
        Stage-CommonAssets
    }
    "5" {
        Build-WindowsReader
        Stage-CommonAssets
    }
}

Write-Host "[build-v2] Done."
