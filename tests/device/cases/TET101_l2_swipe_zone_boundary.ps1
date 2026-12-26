# Real-device case: TET101 l2_swipe_zone_boundary
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
Invoke-TestCase -TaskId 'TET101' -Name 'l2_swipe_zone_boundary' -Body {
    $patReturnL1 = '\u8fd4\u56de L1'
    $patSociety = '\u793e\u4f1a\u4e0e\u6559\u80b2'
    $patMilitary = '\u519b\u4e8b\u4e0e\u56fd\u9632'
    $patMath = '\u6570\u5b66\u4e0e\u7269\u7406'
    $patLiterature = '\u6587\u5b66\u4e0e\u5c0f\u8bf4'

    Start-AppFresh | Out-Null
    Start-Sleep -Milliseconds 900
    $hierarchy = Get-UiHierarchy -Name 'tet101-before'
    Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'TET101 L2 zone boundary'
    $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.185 -FractionY 0.392
    Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
    $l2 = Wait-UiMatch -TimeoutSec 5 -Name 'tet101-l2' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patReturnL1)
    }
    if (-not $l2.Matched) {
        throw ('L2 shelf did not open: ' + (Get-UiLabelSummary -Hierarchy $l2.Hierarchy))
    }
    Start-Sleep -Milliseconds 400
    $surface = Get-UiSurfaceBounds -Hierarchy $l2.Hierarchy
    $y = [int]($surface.Top + $surface.Height * 0.5)
    $x1 = [int]($surface.Left + $surface.Width * 0.8)
    $x2 = [int]($surface.Left + $surface.Width * 0.2)

    Invoke-DeviceSwipe -X1 $x1 -Y1 $y -X2 $x2 -Y2 $y -DurationMs 220
    $c7 = Wait-UiMatch -TimeoutSec 4 -Name 'tet101-l2-7' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patSociety)
    }
    if (-not $c7.Matched) { throw ('Left swipe did not reach category 7: ' + (Get-UiLabelSummary -Hierarchy $c7.Hierarchy)) }
    $surface = Get-UiSurfaceBounds -Hierarchy $c7.Hierarchy
    $y = [int]($surface.Top + $surface.Height * 0.5)
    $x1 = [int]($surface.Left + $surface.Width * 0.8)
    $x2 = [int]($surface.Left + $surface.Width * 0.2)

    Invoke-DeviceSwipe -X1 $x1 -Y1 $y -X2 $x2 -Y2 $y -DurationMs 220
    $c8 = Wait-UiMatch -TimeoutSec 4 -Name 'tet101-l2-8' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patMilitary)
    }
    if (-not $c8.Matched) { throw ('Second left swipe did not reach category 8: ' + (Get-UiLabelSummary -Hierarchy $c8.Hierarchy)) }
    $surface = Get-UiSurfaceBounds -Hierarchy $c8.Hierarchy
    $y = [int]($surface.Top + $surface.Height * 0.5)
    $x1 = [int]($surface.Left + $surface.Width * 0.8)
    $x2 = [int]($surface.Left + $surface.Width * 0.2)
    $edgeShot = Save-DeviceScreenshot -Name 'tet101-boundary-before.png'

    Invoke-DeviceSwipe -X1 $x1 -Y1 $y -X2 $x2 -Y2 $y -DurationMs 220
    $log = Wait-ForLogMatch -Pattern 'shelf_switch boundary category=8 zone=B' -TimeoutSec 3
    if ($log -notmatch 'shelf_switch boundary category=8 zone=B') {
        throw 'Swiping left at the zone B boundary did not log the boundary hold at category 8.'
    }
    Start-Sleep -Milliseconds 400
    $after = Get-UiHierarchy -Name 'tet101-after-boundary'
    if (-not (Find-UiLabelNode -Hierarchy $after -Pattern $patMilitary)) {
        throw ('Boundary swipe left category 8 instead of staying at the zone edge: ' + (Get-UiLabelSummary -Hierarchy $after))
    }
    if (Find-UiLabelNode -Hierarchy $after -Pattern $patMath) {
        throw 'Boundary swipe crossed into zone C category 9.'
    }
    if (Find-UiLabelNode -Hierarchy $after -Pattern $patLiterature) {
        throw 'Boundary swipe wrapped around to category 1.'
    }
    if ($log -match 'shelf_switch adjacent shelf from=8 to=9') {
        throw 'Boundary swipe logged an illegal cross-zone adjacent switch from 8 to 9.'
    }
    Start-Sleep -Milliseconds 200
    $edgeAfter = Save-DeviceScreenshot -Name 'tet101-boundary-after.png'
    $diff = Compare-DeviceScreenshots -Before $edgeShot -After $edgeAfter
    return ("TET101 L2 boundary hold at category 8 (zone B); no cross-zone switch, changed_fraction=$($diff.changed_fraction)")
}
