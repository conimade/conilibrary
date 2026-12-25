# Real-device case: T58 l1_scene_landmarks_tap_hit_and_highlight
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T58
    Invoke-TestCase -TaskId 'T58' -Name 'l1_scene_landmarks_tap_hit_and_highlight' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't58-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'L1 landmark tap flow'
        # Projected screen fractions observed from the Rust raycast:
        # pinned ring ~50.0% height, reading area right side, entrance bottom.
        $targets = @(
            @{ Name = 'pinned_ring'; Log = 'Landmark\("pinned_ring"\)'; X = 0.5; Y = 0.5 },
            @{ Name = 'reading_area'; Log = 'Landmark\("reading_area"\)'; X = 0.852; Y = 0.483 },
            @{ Name = 'entrance'; Log = 'Landmark\("entrance"\)'; X = 0.5; Y = 0.641 }
        )
        $results = @()
        foreach ($target in $targets) {
            $point = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX $target.X -FractionY $target.Y
            $before = Save-DeviceScreenshot -Name ("t58-$($target.Name)-before.png")
            Invoke-DeviceTap -X $point.X -Y $point.Y
            Start-Sleep -Milliseconds 650
            $after = Save-DeviceScreenshot -Name ("t58-$($target.Name)-after.png")
            $diff = Compare-DeviceScreenshots -Before $before -After $after
            $log = Get-DeviceLogcat
            if ($log -notmatch ("selected " + $target.Log)) {
                throw ("Tapping projected L1 landmark '$($target.Name)' at ($($point.X),$($point.Y)) did not log a Rust hit. Labels: " + (Get-UiLabelSummary -Hierarchy (Get-UiHierarchy -Name 't58-debug' -NoEvidence)))
            }
            if ($diff.changed_fraction -lt 0.0002) {
                throw ("Tapping L1 landmark '$($target.Name)' changed no visible highlight (changed_fraction=$($diff.changed_fraction), changed_pixels=$($diff.changed_pixels))")
            }
            $results += "$($target.Name)=hit/diff $($diff.changed_fraction)"
        }
        return ("L1 landmarks responded to scene taps with Rust raycast hits and visible highlight changes: " + ($results -join '; '))
    }
