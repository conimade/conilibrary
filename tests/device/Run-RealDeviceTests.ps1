# Real-device UIAutomator test suite loader (ADB over USB).
# Windows PowerShell 5.1 compatible. ASCII-only source.
#
# Layout:
#   tests/device/Common.ps1        shared helpers for real-device cases
#   tests/device/cases/*.ps1       one self-contained case per test task
#   tests/device/Run-RealDeviceTests.ps1  loads Common.ps1 and all cases
#
# Add or edit a test by creating/editing a file under tests/device/cases/.
# Do not add new inline cases to this loader.

. (Join-Path $PSScriptRoot 'Common.ps1')

function Invoke-RealDeviceTests {
    Write-Host ''
    Write-Host '=== REAL-DEVICE UIAUTOMATOR TESTS (ADB over USB) ===' -ForegroundColor Cyan

    $casesDir = Join-Path $PSScriptRoot 'cases'
    $caseFiles = @(Get-ChildItem -LiteralPath $casesDir -Filter '*.ps1' -File | Sort-Object Name)
    if ($caseFiles.Count -eq 0) {
        throw "No real-device case scripts found under $casesDir"
    }

    foreach ($caseFile in $caseFiles) {
        . $caseFile.FullName
    }
}
