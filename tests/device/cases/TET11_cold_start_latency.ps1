# Real-device case: TET11 cold_start_latency
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ TET11
    Invoke-TestCase -TaskId 'TET11' -Name 'cold_start_latency' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 350
        Invoke-AdbShell 'am force-stop com.vplib' | Out-Null
        Start-Sleep -Milliseconds 500
        $launch = Invoke-Adb -Arguments @('shell', 'am', 'start', '-W', '-n', $script:MainActivity)
        if ($launch.ExitCode -ne 0 -or $launch.Output -notmatch 'Status: ok') {
            throw ("Cold start failed: " + ($launch.Output + ' ' + $launch.Error))
        }
        if ($launch.Output -notmatch 'LaunchState:\s*COLD') {
            throw ("am start -W did not report a COLD launch. Output: " + $launch.Output)
        }
        if ($launch.Output -notmatch 'TotalTime:\s*(\d+)') {
            throw ("am start -W did not report TotalTime. Output: " + $launch.Output)
        }
        $totalMs = [int]$Matches[1]
        Start-Sleep -Milliseconds 700
        $hierarchy = Get-UiHierarchy -Name 'tet11-after-launch'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'Cold-start latency flow'
        if ($totalMs -gt 2500) {
            throw ("PRD requires Android cold start to visible L1 <= 2500 ms; measured TotalTime=${totalMs} ms. Missing feature: cold-start optimization.")
        }
        return ("Cold start to L1 chrome measured TotalTime=${totalMs} ms (<= 2500 ms)")
    }
