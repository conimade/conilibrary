# Real-device case: T61 shelf_tap_flies_into_l2_flow
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T61
    Invoke-TestCase -TaskId 'T61' -Name 'shelf_tap_flies_into_l2_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't61-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'Shelf fly-in flow'
        $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.185 -FractionY 0.392
        $before = Save-DeviceScreenshot -Name 't61-before.png'
        Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
        Start-Sleep -Milliseconds 1600
        $after = Save-DeviceScreenshot -Name 't61-after.png'
        $diff = Compare-DeviceScreenshots -Before $before -After $after
        $log = Get-DeviceLogcat
        $flyLog = ($log -match '(?i)(fly_to_shelf|flying to shelf|entered L2|L2 shelf|shelf view|transition.*shelf)')
        if (($diff.changed_fraction -lt 0.20) -and (-not $flyLog)) {
            throw ("Tapping the L1 category shelf group at ($($shelfPoint.X),$($shelfPoint.Y)) only changed the highlight (changed_fraction=$($diff.changed_fraction)) with no camera fly-in or L2 shelf log. Missing feature: shelf-tap camera fly-in transition to L2.")
        }
        if ($log -notmatch 'selected Shelf\(id=\d+\)') {
            throw "Tapping a category shelf group did not deliver the shelf hit through the dedicated onNativeShelfSelected contract (missing 'selected Shelf(id=...)' log marker)."
        }
        return ("category shelf tap flew into L2 view with changed_fraction=$($diff.changed_fraction), log_marker=$flyLog, shelf_contract=selected Shelf(id)")
    }
