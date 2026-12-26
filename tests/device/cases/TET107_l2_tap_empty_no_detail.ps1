# Real-device case: TET107 l2_tap_empty_no_detail
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
Invoke-TestCase -TaskId 'TET107' -Name 'l2_tap_empty_no_detail' -Body {
    $patReturnL1 = '\u8fd4\u56de L1'
    $patDetail = '\u4e66\u7c4d\u8be6\u60c5'
    $patStart = '\u5f00\u59cb\u9605\u8bfb'

    Start-AppFresh | Out-Null
    Start-Sleep -Milliseconds 900
    $hierarchy = Get-UiHierarchy -Name 'tet107-before'
    Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'TET107 L2 empty tap'
    $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.185 -FractionY 0.392
    Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
    $l2 = Wait-UiMatch -TimeoutSec 5 -Name 'tet107-l2' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patReturnL1)
    }
    if (-not $l2.Matched) {
        throw ('L2 shelf did not open: ' + (Get-UiLabelSummary -Hierarchy $l2.Hierarchy))
    }
    Start-Sleep -Milliseconds 450
    $logBefore = Get-DeviceLogcat
    if ($logBefore -match 'spine selected book=') {
        throw 'Unexpected spine selection log appeared before tapping the shelf.'
    }
    $surface = Get-UiSurfaceBounds -Hierarchy $l2.Hierarchy
    $before = Save-DeviceScreenshot -Name 'tet107-l2-before-tap.png'

    # Tap a decorative filler-spine / blank shelf region away from the single
    # real book in this fixture shelf.
    $tapX = [int]($surface.Left + $surface.Width * 0.72)
    $tapY = [int]($surface.Top + $surface.Height * 0.56)
    Invoke-DeviceTap -X $tapX -Y $tapY
    Start-Sleep -Milliseconds 750

    $afterHierarchy = Get-UiHierarchy -Name 'tet107-after-tap'
    if (Find-UiLabelNode -Hierarchy $afterHierarchy -Pattern $patDetail) {
        throw 'Tapping a blank/decorative L2 shelf area opened the book detail sheet.'
    }
    if (Find-UiLabelNode -Hierarchy $afterHierarchy -Pattern $patStart) {
        throw 'Tapping a blank/decorative L2 shelf area exposed the start-reading action.'
    }
    if (-not (Find-UiLabelNode -Hierarchy $afterHierarchy -Pattern $patReturnL1)) {
        throw ('Tapping a blank L2 shelf area dismissed the shelf view: ' + (Get-UiLabelSummary -Hierarchy $afterHierarchy))
    }
    $logAfter = Get-DeviceLogcat
    if ($logAfter -match 'spine selected book=') {
        throw 'Tapping a blank/decorative L2 shelf area falsely logged a spine selection.'
    }
    $after = Save-DeviceScreenshot -Name 'tet107-l2-after-tap.png'
    $diff = Compare-DeviceScreenshots -Before $before -After $after
    if ($diff.changed_fraction -gt 0.08) {
        throw ("Tapping a blank L2 area caused an unexpected large visual change: changed_fraction=$($diff.changed_fraction)")
    }
    return ("TET107 blank/filler L2 shelf tap opened no book detail and logged no spine selection; changed_fraction=$($diff.changed_fraction)")
}
