# Real-device case: T10 l1_tap_highlight_visual_feedback
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T10
    Invoke-TestCase -TaskId 'T10' -Name 'l1_tap_highlight_visual_feedback' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't10-before'
        $center = Get-SurfaceCenter -Hierarchy $hierarchy
        $before = Save-DeviceScreenshot -Name 't10-before.png'
        Invoke-DeviceTap -X $center.X -Y $center.Y
        Start-Sleep -Milliseconds 800
        $after = Save-DeviceScreenshot -Name 't10-after.png'
        $diff = Compare-DeviceScreenshots -Before $before -After $after
        $log = Get-DeviceLogcat
        Save-LogcatArtifact -Name 't10-tap-logcat.txt' -Text $log | Out-Null
        $problems = @()
        if ($log -notmatch 'L1 tap at \(') {
            $problems += "no Rust 'L1 tap at' log after tapping SurfaceView center ($($center.X),$($center.Y))"
        }
        if ($diff.changed_fraction -lt 0.0005) {
            $problems += ("tap produced no visible frame change (changed_fraction={0}, changed_pixels={1}, mean_abs_diff={2})" -f $diff.changed_fraction, $diff.changed_pixels, $diff.mean_abs_diff)
        }
        $beforeStats = Get-ImageStats -Path $before
        if ($beforeStats.non_black_fraction -lt 0.2) {
            $problems += ("pre-tap frame itself is black (non_black_fraction={0})" -f $beforeStats.non_black_fraction)
        }
        if ($problems.Count -gt 0) { throw ($problems -join '; ') }
        return ("tap at ($($center.X),$($center.Y)) logged hit and changed frame: changed_fraction=$($diff.changed_fraction), changed_pixels=$($diff.changed_pixels), bbox=$($diff.bbox -join ',')")
    }
