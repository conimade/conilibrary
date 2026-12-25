# Real-device case: T06 surface_lifecycle_15_cycles_lock_background_rotate
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T06
    Invoke-TestCase -TaskId 'T06' -Name 'surface_lifecycle_15_cycles_lock_background_rotate' -Body {
        $origAccel = (Invoke-AdbShell 'settings get system accelerometer_rotation').Output.Trim()
        $origUser = (Invoke-AdbShell 'settings get system user_rotation').Output.Trim()
        $problems = @()
        $launchFailures = 0
        $logParts = New-Object System.Collections.ArrayList
        $logFilter = 'VplibRender:V AndroidRuntime:E DEBUG:F libc:F ActivityManager:E *:S'
        try {
            Start-AppFresh | Out-Null
            Invoke-AdbShell 'settings put system accelerometer_rotation 0' | Out-Null
            Start-Sleep -Milliseconds 700
            [void]$logParts.Add((Get-DeviceLogcat -Filter $logFilter))

            for ($cycle = 1; $cycle -le 15; $cycle++) {
                $rotation = 1
                if (($cycle % 2) -eq 0) { $rotation = 0 }
                Invoke-AdbShell "settings put system user_rotation $rotation" | Out-Null
                Start-Sleep -Milliseconds 180

                Invoke-AdbShell 'input keyevent KEYCODE_HOME' | Out-Null
                Start-Sleep -Milliseconds 180
                $relaunch = Invoke-Adb -Arguments @('shell', 'am', 'start', '-W', '-n', $script:MainActivity)
                if ($relaunch.ExitCode -ne 0 -or $relaunch.Output -notmatch 'Status: ok') {
                    $launchFailures++
                }
                Start-Sleep -Milliseconds 220

                Invoke-AdbShell 'input keyevent KEYCODE_SLEEP' | Out-Null
                Start-Sleep -Milliseconds 220
                Invoke-AdbShell 'input keyevent KEYCODE_WAKEUP' | Out-Null
                Start-Sleep -Milliseconds 160
                Invoke-AdbShell 'wm dismiss-keyguard' | Out-Null
                Start-Sleep -Milliseconds 260
                [void]$logParts.Add((Get-DeviceLogcat -Filter $logFilter))
            }

            Invoke-Adb -Arguments @('shell', 'am', 'start', '-W', '-n', $script:MainActivity) | Out-Null
            Start-Sleep -Milliseconds 700
            [void]$logParts.Add((Get-DeviceLogcat -Filter $logFilter))
        } finally {
            if ($origAccel -match '^\d+$') { Invoke-AdbShell "settings put system accelerometer_rotation $origAccel" | Out-Null }
            if ($origUser -match '^\d+$') { Invoke-AdbShell "settings put system user_rotation $origUser" | Out-Null }
            Invoke-AdbShell 'input keyevent KEYCODE_WAKEUP' | Out-Null
            Invoke-AdbShell 'wm dismiss-keyguard' | Out-Null
        }

        $log = ($logParts -join "`n")
        $crashLog = Get-DeviceCrashLogcat
        Save-LogcatArtifact -Name 't06-lifecycle-logcat.txt' -Text $log | Out-Null
        Save-LogcatArtifact -Name 't06-lifecycle-crash.txt' -Text $crashLog | Out-Null
        $combined = $log + "`n" + $crashLog
        $forbidden = Get-ForbiddenLogMatch -Log $combined
        if ($forbidden) { $problems += "forbidden lifecycle/crash log matched: $forbidden" }
        if ($launchFailures -gt 0) { $problems += "$launchFailures of 15 relaunches did not return Status: ok" }
        $appPid = Get-AppPid
        if ($appPid -le 0) { $problems += 'com.vplib process not alive after 15 lifecycle cycles' }
        $hierarchy = Get-UiHierarchy -Name 't06-after'
        if ($hierarchy.RootPackage -ne $script:PackageName) {
            $problems += "foreground package after stress is '$($hierarchy.RootPackage)'"
        }
        if ($combined -notmatch 'render thread started for LibrarySurfaceView') {
            $problems += 'logcat has no render-thread start marker for the lifecycle session'
        }
        if ($problems.Count -gt 0) { throw ($problems -join '; ') }
        $vkErrors = ([regex]::Matches($combined, 'VK_ERROR_SURFACE_LOST_KHR')).Count
        return ("15 lock/sleep+wake/background/rotation cycles completed; process alive pid=$appPid; foreground=$($hierarchy.RootPackage); VK_ERROR_SURFACE_LOST_KHR count=$vkErrors; no crash/ANR/surface-release timeout in logcat")
    }
