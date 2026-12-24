# ConiLibrary real-device test runner (ADB over USB + UIAutomator).
# Windows PowerShell 5.1 compatible. Only device-side human-interaction tests.
#
# Usage:
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File tests\run-tests.ps1
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File tests\run-tests.ps1 -DeviceId 7e04e251

param(
    [string]$DeviceId = '',
    [string]$Package = 'com.vplib',
    [string]$Activity = 'com.vplib/.MainActivity',
    [string]$ArtifactDir = '',
    [string]$Task = ''
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$repoRootPath = Split-Path -Parent $PSScriptRoot
$libDir = Join-Path $PSScriptRoot 'lib'

. (Join-Path $libDir 'TestHarness.ps1')
. (Join-Path $libDir 'Device.ps1')
. (Join-Path $libDir 'UiAutomator.ps1')
. (Join-Path $PSScriptRoot 'device\Run-RealDeviceTests.ps1')

if (-not $ArtifactDir) {
    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
    $ArtifactDir = Join-Path $env:TEMP ("opencode\conilibrary\test-runs\$stamp")
}

try {
    Initialize-TestRun -ArtifactDir $ArtifactDir
    $script:ArtifactDir = $ArtifactDir
    $script:RepoRoot = $repoRootPath
    $script:TaskFilter = $Task

    $deviceInfo = Initialize-DeviceContext -RepoRoot $repoRootPath -ArtifactDir $ArtifactDir -DeviceId $DeviceId -Package $Package -Activity $Activity
    Write-Host ("Device: {0} {1} (serial {2}), Android {3} / SDK {4}, {5}" -f $deviceInfo.model, $deviceInfo.abi, $deviceInfo.serial, $deviceInfo.release, $deviceInfo.sdk, $deviceInfo.resolution) -ForegroundColor Cyan

    Invoke-RealDeviceTests

    if ($script:TestResults.Count -eq 0) {
        throw ("No real-device test matched -Task '$Task'.")
    }

    $summary = Save-TestReport -ArtifactDir $ArtifactDir -DeviceInfo $deviceInfo -SuiteName 'ConiLibrary real-device UIAutomator suite'
    if ($summary.totals.failed -gt 0) { exit 1 }
    exit 0
} catch {
    Write-Host ('TEST RUN ABORTED: ' + $_.Exception.Message) -ForegroundColor Red
    exit 2
}
