#!/usr/bin/env pwsh
<#
.SYNOPSIS
    Cross-compile the Rust core (vplib-ffi) for Android ABIs with cargo-ndk.

.DESCRIPTION
    Builds split native libraries using vplib-ffi Cargo features:
      library -> libvplib_library.so (ConiLibrary: scene, renderer, sync, JNI)
      reader  -> libvplib_reader.so  (ConiReader: reader + classifier only)
    Each artifact is copied to its own module's jniLibs/<abi>/ directory.
    Warns when a produced .so exceeds the size threshold.

.EXAMPLE
    ./scripts/build-rust.ps1
    ./scripts/build-rust.ps1 -Component reader
    ./scripts/build-rust.ps1 -Component all -Abi arm64-v8a -DebugBuild
#>
[CmdletBinding()]
param(
    [ValidateSet("arm64-v8a")]
    [string[]]$Abi = @("arm64-v8a"),

    [ValidateSet("library", "reader", "all")]
    [string]$Component = "all",

    [switch]$DebugBuild,

    [ValidateRange(1, 1024)]
    [int]$SizeWarnMb = 10
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot   = Split-Path -Parent $PSScriptRoot
$RustDir    = Join-Path $RepoRoot "rust-core"
$Crate      = "vplib-ffi"
$Artifact   = "libvplib_ffi.so"
$AndroidApi = 26

$Components = @{
    "library" = @{
        Feature    = "library"
        OutputName = "libvplib_library.so"
        JniDir     = Join-Path $RepoRoot "app-library\src\main\jniLibs"
    }
    "reader" = @{
        Feature    = "reader"
        OutputName = "libvplib_reader.so"
        JniDir     = Join-Path $RepoRoot "app-reader\src\main\jniLibs"
    }
}

$Selected = if ($Component -eq "all") { @("library", "reader") } else { @($Component) }

$AbiToRustTarget = @{
    "arm64-v8a" = "aarch64-linux-android"
}

function Copy-SharedCppRuntime {
    param([string]$NdkPath, [string]$Abi, [string]$DestDir)
    $triple = $AbiToRustTarget[$Abi]
    if (-not $triple) { return }
    $prebuiltRoot = Join-Path $NdkPath "toolchains\llvm\prebuilt"
    if (-not (Test-Path -LiteralPath $prebuiltRoot -PathType Container)) {
        throw "NDK llvm prebuilt directory not found: $prebuiltRoot"
    }
    $prebuilt = Get-ChildItem -LiteralPath $prebuiltRoot -Directory | Select-Object -First 1
    if (-not $prebuilt) { throw "NDK llvm prebuilt platform not found under $prebuiltRoot" }
    $source = Join-Path $prebuilt.FullName ("sysroot\usr\lib\{0}\libc++_shared.so" -f $triple)
    if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
        throw "NDK shared C++ runtime not found: $source"
    }
    Copy-Item -LiteralPath $source -Destination (Join-Path $DestDir "libc++_shared.so") -Force
}

function Resolve-AndroidNdk {
    $candidates = @()
    if ($env:ANDROID_NDK_HOME) { $candidates += $env:ANDROID_NDK_HOME }
    if ($env:ANDROID_NDK_ROOT) { $candidates += $env:ANDROID_NDK_ROOT }
    foreach ($sdk in @($env:ANDROID_HOME, $env:ANDROID_SDK_ROOT)) {
        if (-not $sdk) { continue }
        $ndkRoot = Join-Path $sdk "ndk"
        if (-not (Test-Path -LiteralPath $ndkRoot -PathType Container)) { continue }
        $versions = Get-ChildItem -LiteralPath $ndkRoot -Directory | Sort-Object {
            try { [version]$_.Name } catch { [version]"0.0" }
        } -Descending
        foreach ($v in $versions) { $candidates += $v.FullName }
    }
    foreach ($c in $candidates) {
        if (-not (Test-Path -LiteralPath $c -PathType Container)) { continue }
        if ((Test-Path (Join-Path $c "source.properties")) -and
            (Test-Path (Join-Path $c "toolchains\llvm\prebuilt"))) {
            return (Resolve-Path -LiteralPath $c).Path
        }
    }
    throw "Android NDK not found. Set ANDROID_NDK_HOME (or ANDROID_HOME) to a valid NDK installation."
}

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

Write-Host "[build-rust] Repo root : $RepoRoot"
Write-Host "[build-rust] Abis      : $($Abi -join ', ')"
Write-Host "[build-rust] Component : $Component"
Write-Host "[build-rust] Profile   : $(if ($DebugBuild) { 'debug' } else { 'release' })"

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "cargo not found in PATH. Install the Rust toolchain first."
}
$ndkProbe = Invoke-Native "cargo" @("ndk", "--version")
if ($ndkProbe -ne 0) {
    throw "cargo-ndk subcommand not found. Install it with: cargo install cargo-ndk --locked"
}

$NdkPath = Resolve-AndroidNdk
$env:ANDROID_NDK_HOME = $NdkPath
Write-Host "[build-rust] NDK       : $NdkPath"

# Ensure the Rust Android targets are installed.
$needTargets = @($Abi | ForEach-Object { $AbiToRustTarget[$_] })
if (Get-Command rustup -ErrorAction SilentlyContinue) {
    $installedRaw = & rustup target list --installed 2>$null
    $installed = @($installedRaw | ForEach-Object { "$_".Trim() })
    foreach ($t in $needTargets) {
        if ($installed -notcontains $t) {
            Write-Host "[build-rust] Installing Rust target $t ..."
            $addCode = Invoke-Native "rustup" @("target", "add", $t)
            if ($addCode -ne 0) { throw "Failed to install Rust target: $t" }
        }
    }
}

$limitBytes = [int64]$SizeWarnMb * 1MB
$failed = $false

foreach ($name in $Selected) {
    $spec = $Components[$name]
    $jniDir = $spec.JniDir
    New-Item -ItemType Directory -Force -Path $jniDir | Out-Null

    $cargoArgs = @("ndk", "--platform", "$AndroidApi")
    foreach ($a in $Abi) { $cargoArgs += @("-t", $a) }
    $cargoArgs += @("-o", $jniDir, "build", "-p", $Crate, "--no-default-features", "--features", $spec.Feature)
    if (-not $DebugBuild) { $cargoArgs += "--release" }

    Push-Location -LiteralPath $RustDir
    try {
        Write-Host "[build-rust] Running: cargo $($cargoArgs -join ' ')"
        $buildCode = Invoke-Native "cargo" $cargoArgs
        if ($buildCode -ne 0) { throw "cargo ndk build failed for $name with exit code $buildCode" }
    } finally {
        Pop-Location
    }

    foreach ($a in $Abi) {
        $abiDir = Join-Path $jniDir $a
        $src = Join-Path $abiDir $Artifact
        $dst = Join-Path $abiDir $spec.OutputName
        if (-not (Test-Path -LiteralPath $src -PathType Leaf)) {
            Write-Error "[build-rust] Expected artifact not found: $src" -ErrorAction Continue
            $failed = $true
            continue
        }
        Move-Item -LiteralPath $src -Destination $dst -Force
        Copy-SharedCppRuntime -NdkPath $NdkPath -Abi $a -DestDir $abiDir
        $size = (Get-Item -LiteralPath $dst).Length
        $sizeMb = "{0:N2}" -f ($size / 1MB)
        if ($size -gt $limitBytes) {
            Write-Warning ("[build-rust] {0} size {1} MB exceeds the {2} MB warning threshold" -f $dst, $sizeMb, $SizeWarnMb)
        }
        Write-Host ("[build-rust] OK {0} {1} -> {2} ({3} MB)" -f $name, $a, $dst, $sizeMb)
    }
}

if ($failed) { exit 1 }
Write-Host "[build-rust] Done."
exit 0
