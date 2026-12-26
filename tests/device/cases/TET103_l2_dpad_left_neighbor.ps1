# Real-device case: TET103 l2_dpad_left_neighbor
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
Invoke-TestCase -TaskId 'TET103' -Name 'l2_dpad_left_neighbor' -Body {
    $patEconomy = '\u7ecf\u6d4e\u4e0e\u7ba1\u7406'
    $patPolitics = '\u653f\u6cbb\u4e0e\u6cd5\u5f8b'
    $patReturnL1 = '\u8fd4\u56de L1'

    Start-AppFresh | Out-Null
    Start-Sleep -Milliseconds 900
    $hierarchy = Get-UiHierarchy -Name 'tet103-before'
    Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'TET103 L2 DPAD left'
    $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.185 -FractionY 0.392
    Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
    $l2 = Wait-UiMatch -TimeoutSec 5 -Name 'tet103-l2' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patReturnL1)
    }
    if (-not $l2.Matched) {
        throw ('L2 shelf did not open before DPAD_LEFT: ' + (Get-UiLabelSummary -Hierarchy $l2.Hierarchy))
    }
    if (-not (Find-UiLabelNode -Hierarchy $l2.Hierarchy -Pattern $patEconomy)) {
        throw ('Expected to start on category 6 before DPAD_LEFT: ' + (Get-UiLabelSummary -Hierarchy $l2.Hierarchy))
    }
    Start-Sleep -Milliseconds 350
    $before = Save-DeviceScreenshot -Name 'tet103-shelf-6.png'
    Invoke-AdbShell 'input keyevent KEYCODE_DPAD_LEFT' | Out-Null
    $switched = Wait-UiMatch -TimeoutSec 4 -Name 'tet103-l2-prev' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patPolitics)
    }
    if (-not $switched.Matched) {
        throw ('DPAD_LEFT in L2 did not switch to the left neighbour category 5: ' + (Get-UiLabelSummary -Hierarchy $switched.Hierarchy))
    }
    $log = Wait-ForLogMatch -Pattern 'shelf_switch adjacent shelf from=6 to=5 zone=B source=key' -TimeoutSec 2
    if ($log -notmatch 'shelf_switch adjacent shelf from=6 to=5 zone=B source=key') {
        throw 'DPAD_LEFT switched to category 5 without the keyboard shelf_switch log marker.'
    }
    Start-Sleep -Milliseconds 300
    $after = Save-DeviceScreenshot -Name 'tet103-shelf-5.png'
    $diff = Compare-DeviceScreenshots -Before $before -After $after
    if ($diff.changed_fraction -lt 0.05) {
        throw ("DPAD_LEFT switched shelf but screenshot changed_fraction=$($diff.changed_fraction) was too small.")
    }
    return ("TET103 DPAD_LEFT switched category 6 -> 5; changed_fraction=$($diff.changed_fraction)")
}
