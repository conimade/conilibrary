# Real-device case: TET12 l1_rotation_rebuild
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ TET12
    Invoke-TestCase -TaskId 'TET12' -Name 'l1_rotation_rebuild' -Body {
        $origAccel = (Invoke-AdbShell 'settings get system accelerometer_rotation').Output.Trim()
        $origUser = (Invoke-AdbShell 'settings get system user_rotation').Output.Trim()
        $problems = @()
        $details = @()
        try {
            Start-AppFresh | Out-Null
            Invoke-AdbShell 'settings put system accelerometer_rotation 0' | Out-Null
            Start-Sleep -Milliseconds 700
            foreach ($rot in @(1, 0)) {
                Invoke-AdbShell "settings put system user_rotation $rot" | Out-Null
                Start-Sleep -Milliseconds 900
                $name = "tet12-rot$rot"
                $h = Get-UiHierarchy -Name $name
                $appPid = Get-AppPid
                if ($appPid -le 0) { $problems += "process died after rotation to $rot" }
                $surface = $null
                try { $surface = Get-UiSurfaceBounds -Hierarchy $h } catch { $problems += "SurfaceView missing after rotation to $rot" }
                $shot = Save-DeviceScreenshot -Name "$name.png"
                $stats = Get-ImageStats -Path $shot
                if ($stats.non_black_fraction -lt 0.2) { $problems += "black frame after rotation to $rot (non_black_fraction=$($stats.non_black_fraction))" }
                $details += ("rot${rot}:surface=" + $(if ($surface) { $surface.BoundsText } else { 'missing' }) + ":non_black=$($stats.non_black_fraction)")
            }
            $log = Get-DeviceLogcat
            if ($log -match 'VK_ERROR_SURFACE_LOST_KHR') { $problems += 'logcat contains VK_ERROR_SURFACE_LOST_KHR' }
            if ($log -match '(?i)FATAL EXCEPTION|ANR in com\.vplib') { $problems += 'logcat contains FATAL/ANR' }
            if ($problems.Count -gt 0) { throw ($problems -join '; ') }
        } finally {
            if ($origAccel -match '^[01]$') { Invoke-AdbShell "settings put system accelerometer_rotation $origAccel" | Out-Null }
            if ($origUser -match '^[0-3]$') { Invoke-AdbShell "settings put system user_rotation $origUser" | Out-Null }
        }
        return ("L1 rotation landscape->portrait rebuilt the surface without black frames or surface-lost errors; " + ($details -join ', '))
    }
