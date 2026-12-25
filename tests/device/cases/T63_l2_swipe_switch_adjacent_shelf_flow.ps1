# Real-device case: T63 l2_swipe_switch_adjacent_shelf_flow
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T63
    Invoke-TestCase -TaskId 'T63' -Name 'l2_swipe_switch_adjacent_shelf_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't63-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'L2 adjacent shelf flow'
        $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.185 -FractionY 0.392
        Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
        Start-Sleep -Milliseconds 1600
        $surface = Get-UiSurfaceBounds -Hierarchy (Get-UiHierarchy -Name 't63-in-l2')
        $y = [int]($surface.Top + $surface.Height * 0.5)
        $before = Save-DeviceScreenshot -Name 't63-shelf-a.png'
        Invoke-DeviceSwipe -X1 ([int]($surface.Left + $surface.Width * 0.8)) -Y1 $y -X2 ([int]($surface.Left + $surface.Width * 0.2)) -Y2 $y -DurationMs 260
        Start-Sleep -Milliseconds 800
        $after = Save-DeviceScreenshot -Name 't63-shelf-b.png'
        $diff = Compare-DeviceScreenshots -Before $before -After $after
        $log = Get-DeviceLogcat
        if (($diff.changed_fraction -lt 0.08) -and ($log -notmatch '(?i)(switch.*shelf|adjacent.*shelf|shelf_switch)')) {
            throw ("Swiping horizontally in L2 did not switch to the adjacent shelf in the same zone (changed_fraction=$($diff.changed_fraction)). Missing feature: L2 shelf view + swipe/arrow neighbor-shelf switching.")
        }
        return ("L2 horizontal swipe switched adjacent shelf with changed_fraction=$($diff.changed_fraction)")
    }
