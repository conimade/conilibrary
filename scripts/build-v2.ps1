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
    $code = Invoke-Native $makensis @("/DAPP_VERSION=2.2.0", $nsi) $RepoRoot
    if ($code -ne 0) { throw "makensis failed ($code)" }
    $installer = Join-Path $DistDir "ConiLibrary-V2.0-Setup.exe"
    if (-not (Test-Path -LiteralPath $installer)) { throw "Expected installer missing: $installer" }
    Write-Host "[build-v2] Installer -> $installer"
}

function Resolve-AndroidSdkDir {
    $localProperties = Join-Path $RepoRoot "local.properties"
    if (Test-Path -LiteralPath $localProperties -PathType Leaf) {
        foreach ($line in [System.IO.File]::ReadAllLines($localProperties)) {
            if ($line -match '^\s*sdk\.dir\s*=\s*(.+?)\s*$') {
                $raw = $Matches[1]
                $sb = New-Object System.Text.StringBuilder
                for ($i = 0; $i -lt $raw.Length; $i++) {
                    if ($raw[$i] -eq '\' -and ($i + 1) -lt $raw.Length) {
                        $i++
                        [void]$sb.Append($raw[$i])
                    } else {
                        [void]$sb.Append($raw[$i])
                    }
                }
                $value = $sb.ToString()
                if ($value -and (Test-Path -LiteralPath $value -PathType Container)) { return $value }
            }
        }
    }
    foreach ($envName in @("ANDROID_HOME", "ANDROID_SDK_ROOT")) {
        $value = [Environment]::GetEnvironmentVariable($envName)
        if ($value -and (Test-Path -LiteralPath $value -PathType Container)) { return $value }
    }
    $default = Join-Path $env:LOCALAPPDATA "Android\Sdk"
    if (Test-Path -LiteralPath $default -PathType Container) { return $default }
    return $null
}

function Resolve-JdkHome {
    if ($env:JAVA_HOME) {
        $javac = Join-Path $env:JAVA_HOME "bin\javac.exe"
        if (Test-Path -LiteralPath $javac -PathType Leaf) { return $env:JAVA_HOME }
    }
    $javaCmd = Get-Command "java.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($javaCmd -and $javaCmd.Source) {
        $parent = Split-Path -Parent (Split-Path -Parent $javaCmd.Source)
        if ($parent -and (Test-Path -LiteralPath (Join-Path $parent "bin\javac.exe") -PathType Leaf)) { return $parent }
    }
    foreach ($base in @("C:\Program Files\Eclipse Adoptium", "C:\Program Files\Java", "C:\Program Files\Microsoft\jdk")) {
        if (-not (Test-Path -LiteralPath $base -PathType Container)) { continue }
        $dirs = Get-ChildItem -LiteralPath $base -Directory -ErrorAction SilentlyContinue | Sort-Object Name -Descending
        foreach ($d in $dirs) {
            if (Test-Path -LiteralPath (Join-Path $d.FullName "bin\javac.exe") -PathType Leaf) { return $d.FullName }
        }
    }
    return $null
}

function Resolve-DebugApkPath {
    param([string]$Module)
    $debugDir = Join-Path $RepoRoot ("{0}\build\outputs\apk\debug" -f $Module)
    $expected = Join-Path $debugDir ("{0}-debug.apk" -f $Module)
    if ((Test-Path -LiteralPath $expected -PathType Leaf) -and ((Get-Item -LiteralPath $expected).Length -gt 0)) {
        return $expected
    }
    if (Test-Path -LiteralPath $debugDir -PathType Container) {
        $candidate = Get-ChildItem -LiteralPath $debugDir -Filter "*.apk" -File -ErrorAction SilentlyContinue |
            Where-Object { $_.Name -notlike "*androidTest*" -and $_.Length -gt 0 } |
            Sort-Object LastWriteTime -Descending | Select-Object -First 1
        if ($candidate) {
            if ($candidate.FullName -ne $expected) {
                Copy-Item -LiteralPath $candidate.FullName -Destination $expected -Force
                Write-Host ("[build-v2] Normalized APK name {0} -> {1}" -f $candidate.Name, (Split-Path -Leaf $expected))
            }
            return $expected
        }
    }
    return $null
}

function Assert-AndroidApks {
    $apkLibrary = Resolve-DebugApkPath "app-library"
    $apkReader = Resolve-DebugApkPath "app-reader"
    $missing = @()
    if (-not $apkLibrary) { $missing += "app-library\build\outputs\apk\debug\app-library-debug.apk" }
    if (-not $apkReader) { $missing += "app-reader\build\outputs\apk\debug\app-reader-debug.apk" }
    if ($missing.Count -gt 0) {
        throw ("Android 构建完成但未生成预期 APK：" + [Environment]::NewLine + ($missing -join [Environment]::NewLine))
    }
    foreach ($apk in @($apkLibrary, $apkReader)) {
        $sizeMb = "{0:N2}" -f ((Get-Item -LiteralPath $apk).Length / 1MB)
        Write-Host ("[build-v2] APK -> {0} ({1} MB)" -f $apk, $sizeMb)
    }
    if (-not (Test-Path -LiteralPath $DistDir -PathType Container)) {
        New-Item -ItemType Directory -Path $DistDir -Force | Out-Null
    }
    foreach ($apk in @($apkLibrary, $apkReader)) {
        $target = Join-Path $DistDir (Split-Path -Leaf $apk)
        Copy-Item -LiteralPath $apk -Destination $target -Force
        Write-Host ("[build-v2] APK copied -> {0}" -f $target)
    }
}

function Build-Android {
    # Always rebuild the Rust FFI libraries before assembling the APKs. The
    # previous implementation only built them when the .so files were missing,
    # so changing vplib.udl / Rust sources could silently ship stale native
    # libraries whose UniFFI checksums no longer match the regenerated Kotlin
    # bindings ("Rust 排版引擎未初始化" on device). Cargo is incremental, so an
    # unchanged workspace only relinks/copies.
    $rustScript = Join-Path $PSScriptRoot "build-rust.ps1"
    $rustCode = Invoke-Native "powershell" @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", $rustScript, "-Component", "all") $RepoRoot
    if ($rustCode -ne 0) { throw "Android Rust build failed ($rustCode)" }
    $sdkDir = Resolve-AndroidSdkDir
    if ($sdkDir) {
        $env:ANDROID_HOME = $sdkDir
        $env:ANDROID_SDK_ROOT = $sdkDir
    }
    $jdkHome = Resolve-JdkHome
    if ($jdkHome) {
        $env:JAVA_HOME = $jdkHome
        $jdkBin = Join-Path $jdkHome "bin"
        if (($env:PATH -split ';') -notcontains $jdkBin) { $env:PATH = $jdkBin + ";" + $env:PATH }
    }
    $gradlew = Join-Path $RepoRoot "gradlew.bat"
    $code = Invoke-Native $gradlew @(":app-library:assembleDebug", ":app-reader:assembleDebug") $RepoRoot
    if ($code -ne 0) { throw "Android Gradle build failed ($code)" }
    $apkLibrary = Resolve-DebugApkPath "app-library"
    $apkReader = Resolve-DebugApkPath "app-reader"
    if (-not $apkLibrary -or -not $apkReader) {
        Write-Host "[build-v2] APK missing after Gradle assembleDebug; re-running package tasks..."
        $code = Invoke-Native $gradlew @(":app-library:assembleDebug", ":app-reader:assembleDebug", "--rerun-tasks") $RepoRoot
        if ($code -ne 0) { throw "Android Gradle rebuild failed ($code)" }
    }
    Assert-AndroidApks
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
