# Real-device case: TET102 l2_dpad_right_neighbor
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
Invoke-TestCase -TaskId 'TET102' -Name 'l2_dpad_right_neighbor' -Body {
    $patEconomy = '\u7ecf\u6d4e\u4e0e\u7ba1\u7406'
    $patSociety = '\u793e\u4f1a\u4e0e\u6559\u80b2'
    $patReturnL1 = '\u8fd4\u56de L1'

    Start-AppFresh | Out-Null
    Start-Sleep -Milliseconds 900
    $hierarchy = Get-UiHierarchy -Name 'tet102-before'
    Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'TET102 L2 DPAD right'
    $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.185 -FractionY 0.392
    Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
    $l2 = Wait-UiMatch -TimeoutSec 5 -Name 'tet102-l2' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patReturnL1)
    }
    if (-not $l2.Matched) {
        throw ('L2 shelf did not open before DPAD_RIGHT: ' + (Get-UiLabelSummary -Hierarchy $l2.Hierarchy))
    }
    if (-not (Find-UiLabelNode -Hierarchy $l2.Hierarchy -Pattern $patEconomy)) {
        throw ('Expected to start on category 6 before DPAD_RIGHT: ' + (Get-UiLabelSummary -Hierarchy $l2.Hierarchy))
    }
    Start-Sleep -Milliseconds 350
    $before = Save-DeviceScreenshot -Name 'tet102-shelf-6.png'
    Invoke-AdbShell 'input keyevent KEYCODE_DPAD_RIGHT' | Out-Null
    $switched = Wait-UiMatch -TimeoutSec 4 -Name 'tet102-l2-next' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patSociety)
    }
    if (-not $switched.Matched) {
        throw ('DPAD_RIGHT in L2 did not switch to the right neighbour category 7: ' + (Get-UiLabelSummary -Hierarchy $switched.Hierarchy))
    }
    $log = Wait-ForLogMatch -Pattern 'shelf_switch adjacent shelf from=6 to=7 zone=B source=key' -TimeoutSec 2
    if ($log -notmatch 'shelf_switch adjacent shelf from=6 to=7 zone=B source=key') {
        throw 'DPAD_RIGHT switched to category 7 without the keyboard shelf_switch log marker.'
    }
    Start-Sleep -Milliseconds 300
    $after = Save-DeviceScreenshot -Name 'tet102-shelf-7.png'
    $diff = Compare-DeviceScreenshots -Before $before -After $after
    if ($diff.changed_fraction -lt 0.05) {
        throw ("DPAD_RIGHT switched shelf but screenshot changed_fraction=$($diff.changed_fraction) was too small.")
    }
    return ("TET102 DPAD_RIGHT switched category 6 -> 7; changed_fraction=$($diff.changed_fraction)")
}
