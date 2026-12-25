# Real-device case: TET14 l2_frame_rate
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ TET14
    Invoke-TestCase -TaskId 'TET14' -Name 'l2_frame_rate' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 'tet14-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'L2 frame rate flow'
        $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.185 -FractionY 0.392
        Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
        Start-Sleep -Milliseconds 1600
        $inL2 = Get-UiHierarchy -Name 'tet14-in-l2'
        $surface = Get-UiSurfaceBounds -Hierarchy $inL2
        $y = [int]($surface.Top + $surface.Height * 0.5)
        for ($i = 0; $i -lt 10; $i++) {
            if (($i % 2) -eq 0) {
                Invoke-DeviceSwipe -X1 ([int]($surface.Left + $surface.Width * 0.8)) -Y1 $y -X2 ([int]($surface.Left + $surface.Width * 0.2)) -Y2 $y -DurationMs 180
            } else {
                Invoke-DeviceSwipe -X1 ([int]($surface.Left + $surface.Width * 0.2)) -Y1 $y -X2 ([int]($surface.Left + $surface.Width * 0.8)) -Y2 $y -DurationMs 180
            }
        }
        Start-Sleep -Milliseconds 250
        $pkg = $script:PackageName
        $activity = $script:Activity
        $component = $activity
        if ($activity -match '^(?<pkg>[^/]+)/(?<name>.+)$') {
            $pkgPart = $Matches['pkg']
            $namePart = $Matches['name']
            if ($namePart.StartsWith('.')) {
                $component = "$pkgPart/$pkgPart$namePart"
            }
        }
        $layerCandidates = @(
            "SurfaceView[$component](BLAST)#0",
            "SurfaceView[$component]#0",
            "SurfaceView[$component](BLAST)#1",
            "SurfaceView[$component]#1"
        )
        $presentNs = New-Object System.Collections.Generic.List[long]
        foreach ($layer in $layerCandidates) {
            $latency = Invoke-AdbShell "dumpsys SurfaceFlinger --latency '$layer'"
            $candidateNs = New-Object System.Collections.Generic.List[long]
            $lines = @($latency.Output -split "`r?`n")
            for ($idx = 1; $idx -lt $lines.Count; $idx++) {
                $cols = @($lines[$idx] -split '\s+' | Where-Object { $_ -ne '' })
                if ($cols.Count -ge 3 -and $cols[1] -match '^\d+$' -and [int64]$cols[1] -gt 0 -and [int64]$cols[1] -lt 9000000000000000000) {
                    $candidateNs.Add([int64]$cols[1])
                }
            }
            if ($candidateNs.Count -ge 5) {
                $presentNs = $candidateNs
                break
            }
        }
        if ($presentNs.Count -lt 5) {
            throw ("No Rust/SurfaceView present timestamps were captured during L2 shelf interaction (present frames=$($presentNs.Count)). Missing feature: L2 render frame diagnostics/telemetry and verified >=45fps pacing.")
        }
        $spanNs = [double]($presentNs[$presentNs.Count - 1] - $presentNs[0])
        if ($spanNs -le 0) { throw 'SurfaceFlinger present timestamps had zero span.' }
        $fps = [math]::Round((($presentNs.Count - 1) * 1e9) / $spanNs, 1)
        if ($fps -lt 45.0) {
            throw ("L2 interaction frame rate was ${fps} fps over $($presentNs.Count) frames, below the PRD >=45fps threshold.")
        }
        return ("L2 shelf interaction measured ${fps} fps over $($presentNs.Count) SurfaceView frames (>= 45fps)")
    }
