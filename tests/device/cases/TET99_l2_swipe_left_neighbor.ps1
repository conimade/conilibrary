# Real-device case: TET99 l2_swipe_left_neighbor
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
Invoke-TestCase -TaskId 'TET99' -Name 'l2_swipe_left_neighbor' -Body {
    $patEconomy = '\u7ecf\u6d4e\u4e0e\u7ba1\u7406'
    $patSociety = '\u793e\u4f1a\u4e0e\u6559\u80b2'
    $patReturnL1 = '\u8fd4\u56de L1'

    Start-AppFresh | Out-Null
    Start-Sleep -Milliseconds 900
    $hierarchy = Get-UiHierarchy -Name 'tet99-before'
    Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'TET99 L2 left swipe'
    $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.185 -FractionY 0.392
    Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
    $l2 = Wait-UiMatch -TimeoutSec 5 -Name 'tet99-l2' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patReturnL1)
    }
    if (-not $l2.Matched) {
        throw ('L2 shelf did not open before the left swipe: ' + (Get-UiLabelSummary -Hierarchy $l2.Hierarchy))
    }
    if (-not (Find-UiLabelNode -Hierarchy $l2.Hierarchy -Pattern $patEconomy)) {
        throw ('Expected to start on category 6 (Economy) but title was missing: ' + (Get-UiLabelSummary -Hierarchy $l2.Hierarchy))
    }
    Start-Sleep -Milliseconds 400
    $surface = Get-UiSurfaceBounds -Hierarchy $l2.Hierarchy
    $y = [int]($surface.Top + $surface.Height * 0.5)
    $before = Save-DeviceScreenshot -Name 'tet99-shelf-6.png'

    Invoke-DeviceSwipe -X1 ([int]($surface.Left + $surface.Width * 0.8)) -Y1 $y -X2 ([int]($surface.Left + $surface.Width * 0.2)) -Y2 $y -DurationMs 260
    $switched = Wait-UiMatch -TimeoutSec 4 -Name 'tet99-l2-next' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patSociety)
    }
    if (-not $switched.Matched) {
        throw ('Swiping left in L2 did not switch from category 6 to same-zone category 7: ' + (Get-UiLabelSummary -Hierarchy $switched.Hierarchy))
    }
    $log = Wait-ForLogMatch -Pattern 'shelf_switch adjacent shelf from=6 to=7 zone=B' -TimeoutSec 2
    if ($log -notmatch 'shelf_switch adjacent shelf from=6 to=7 zone=B') {
        throw 'Left swipe switched the title but did not log the adjacent-shelf switch from 6 to 7 in zone B.'
    }
    Start-Sleep -Milliseconds 350
    $after = Save-DeviceScreenshot -Name 'tet99-shelf-7.png'
    $diff = Compare-DeviceScreenshots -Before $before -After $after
    if ($diff.changed_fraction -lt 0.05) {
        throw ("Left swipe changed the shelf but the screenshot diff was too small: changed_fraction=$($diff.changed_fraction)")
    }
    return ("TET99 L2 left swipe switched category 6 -> 7 in zone B; changed_fraction=$($diff.changed_fraction)")
}
