# Real-device case: TET13 l1_frame_rate
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ TET13
    Invoke-TestCase -TaskId 'TET13' -Name 'l1_frame_rate' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 'tet13-before'
        $surface = Get-UiSurfaceBounds -Hierarchy $hierarchy
        $y = [int]($surface.Top + $surface.Height * 0.5)
        Invoke-AdbShell 'dumpsys gfxinfo com.vplib reset' | Out-Null
        for ($i = 0; $i -lt 10; $i++) {
            Invoke-DeviceSwipe -X1 ([int]($surface.Left + $surface.Width * 0.7)) -Y1 $y -X2 ([int]($surface.Left + $surface.Width * 0.3)) -Y2 $y -DurationMs 180
        }
        Start-Sleep -Milliseconds 250
        $layer = "SurfaceView[$($script:PackageName)/$($script:Activity -replace '/', '')]#0"
        $latency = Invoke-AdbShell "dumpsys SurfaceFlinger --latency '$layer'"
        $presentNs = New-Object System.Collections.Generic.List[long]
        $lines = @($latency.Output -split "`r?`n")
        for ($idx = 1; $idx -lt $lines.Count; $idx++) {
            $cols = @($lines[$idx] -split '\s+' | Where-Object { $_ -ne '' })
            if ($cols.Count -ge 3 -and $cols[1] -match '^\d+$' -and [int64]$cols[1] -gt 0) {
                $presentNs.Add([int64]$cols[1])
            }
        }
        if ($presentNs.Count -lt 5) {
            throw ("No Rust/SurfaceView present timestamps were captured during L1 interaction (present frames=$($presentNs.Count)). Missing feature: Android 3D render frame diagnostics/telemetry and verified >=45fps pacing.")
        }
        $spanNs = [double]($presentNs[$presentNs.Count - 1] - $presentNs[0])
        if ($spanNs -le 0) { throw 'SurfaceFlinger present timestamps had zero span.' }
        $fps = [math]::Round((($presentNs.Count - 1) * 1e9) / $spanNs, 1)
        if ($fps -lt 45.0) {
            throw ("L1 interaction frame rate was ${fps} fps over $($presentNs.Count) frames, below the PRD >=45fps threshold.")
        }
        return ("L1 interaction measured ${fps} fps over $($presentNs.Count) SurfaceView frames (>= 45fps)")
    }
