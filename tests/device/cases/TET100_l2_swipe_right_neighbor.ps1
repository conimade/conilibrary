# Real-device case: TET100 l2_swipe_right_neighbor
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
Invoke-TestCase -TaskId 'TET100' -Name 'l2_swipe_right_neighbor' -Body {
    $patEconomy = '\u7ecf\u6d4e\u4e0e\u7ba1\u7406'
    $patSociety = '\u793e\u4f1a\u4e0e\u6559\u80b2'
    $patReturnL1 = '\u8fd4\u56de L1'

    Start-AppFresh | Out-Null
    Start-Sleep -Milliseconds 900
    $hierarchy = Get-UiHierarchy -Name 'tet100-before'
    Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'TET100 L2 right swipe'
    $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.185 -FractionY 0.392
    Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
    $l2 = Wait-UiMatch -TimeoutSec 5 -Name 'tet100-l2' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patReturnL1)
    }
    if (-not $l2.Matched) {
        throw ('L2 shelf did not open before the swipe round-trip: ' + (Get-UiLabelSummary -Hierarchy $l2.Hierarchy))
    }
    Start-Sleep -Milliseconds 400
    $surface = Get-UiSurfaceBounds -Hierarchy $l2.Hierarchy
    $y = [int]($surface.Top + $surface.Height * 0.5)
    $origin = Save-DeviceScreenshot -Name 'tet100-shelf-origin.png'

    Invoke-DeviceSwipe -X1 ([int]($surface.Left + $surface.Width * 0.8)) -Y1 $y -X2 ([int]($surface.Left + $surface.Width * 0.2)) -Y2 $y -DurationMs 260
    $left = Wait-UiMatch -TimeoutSec 4 -Name 'tet100-l2-left' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patSociety)
    }
    if (-not $left.Matched) {
        throw ('First left swipe did not reach category 7: ' + (Get-UiLabelSummary -Hierarchy $left.Hierarchy))
    }
    $surface = Get-UiSurfaceBounds -Hierarchy $left.Hierarchy
    $y = [int]($surface.Top + $surface.Height * 0.5)

    Invoke-DeviceSwipe -X1 ([int]($surface.Left + $surface.Width * 0.2)) -Y1 $y -X2 ([int]($surface.Left + $surface.Width * 0.8)) -Y2 $y -DurationMs 260
    $back = Wait-UiMatch -TimeoutSec 4 -Name 'tet100-l2-back' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patEconomy)
    }
    if (-not $back.Matched) {
        throw ('Right swipe did not return from category 7 to category 6: ' + (Get-UiLabelSummary -Hierarchy $back.Hierarchy))
    }
    $log = Wait-ForLogMatch -Pattern 'shelf_switch adjacent shelf from=7 to=6 zone=B' -TimeoutSec 2
    if ($log -notmatch 'shelf_switch adjacent shelf from=7 to=6 zone=B') {
        throw 'Right swipe returned to category 6 but did not log the adjacent-shelf switch from 7 to 6 in zone B.'
    }
    Start-Sleep -Milliseconds 350
    $restored = Save-DeviceScreenshot -Name 'tet100-shelf-restored.png'
    $diff = Compare-DeviceScreenshots -Before $origin -After $restored
    if ($diff.changed_fraction -gt 0.05) {
        throw ("Right swipe returned to category 6 but the shelf did not restore its original appearance: changed_fraction=$($diff.changed_fraction)")
    }
    return ("TET100 L2 swipe left then right returned category 6 -> 7 -> 6; restored diff=$($diff.changed_fraction)")
}
