# Real-device case: TET15 l3_frame_rate
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ TET15
    Invoke-TestCase -TaskId 'TET15' -Name 'l3_frame_rate' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 'tet15-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'L3 frame rate flow'
        $center = Get-SurfaceCenter -Hierarchy $hierarchy
        Invoke-DeviceTap -X $center.X -Y $center.Y
        $detailWait = Wait-UiMatch -TimeoutSec 3 -Name 'tet15-detail' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatStartReading)
        }
        if (-not $detailWait.Matched) {
            throw 'L3 frame rate flow cannot start: scene tap opened no book detail/start-reading entry.'
        }
        $start = Find-UiLabelNode -Hierarchy $detailWait.Hierarchy -Pattern $script:PatStartReading
        Invoke-UiNodeTap -Node $start | Out-Null
        $readerWait = Wait-UiMatch -TimeoutSec 5 -Name 'tet15-reader' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatReaderPageIndicator)
        }
        if (-not $readerWait.Matched) {
            throw ("Tapping start-reading did not open the L3 reader on the same surface. Labels: " + (Get-UiLabelSummary -Hierarchy $readerWait.Hierarchy))
        }
        Start-Sleep -Milliseconds 500
        $surface = Get-UiSurfaceBounds -Hierarchy $readerWait.Hierarchy
        $y = [int]($surface.Top + $surface.Height * 0.5)
        for ($i = 0; $i -lt 8; $i++) {
            if (($i % 2) -eq 0) {
                Invoke-DeviceSwipe -X1 ([int]($surface.Left + $surface.Width * 0.8)) -Y1 $y -X2 ([int]($surface.Left + $surface.Width * 0.2)) -Y2 $y -DurationMs 200
            } else {
                Invoke-DeviceSwipe -X1 ([int]($surface.Left + $surface.Width * 0.2)) -Y1 $y -X2 ([int]($surface.Left + $surface.Width * 0.8)) -Y2 $y -DurationMs 200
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
            throw ("No Rust/SurfaceView present timestamps were captured during L3 page-turn interaction (present frames=$($presentNs.Count)). Missing feature: L3 render frame diagnostics/telemetry and verified >=45fps pacing.")
        }
        $spanNs = [double]($presentNs[$presentNs.Count - 1] - $presentNs[0])
        if ($spanNs -le 0) { throw 'SurfaceFlinger present timestamps had zero span.' }
        $fps = [math]::Round((($presentNs.Count - 1) * 1e9) / $spanNs, 1)
        if ($fps -lt 45.0) {
            throw ("L3 page-turn frame rate was ${fps} fps over $($presentNs.Count) frames, below the PRD >=45fps threshold.")
        }
        return ("L3 page-turn interaction measured ${fps} fps over $($presentNs.Count) SurfaceView frames (>= 45fps)")
    }
