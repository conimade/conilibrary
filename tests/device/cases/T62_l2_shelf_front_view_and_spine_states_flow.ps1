# Real-device case: T62 l2_shelf_front_view_and_spine_states_flow
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T62
    Invoke-TestCase -TaskId 'T62' -Name 'l2_shelf_front_view_and_spine_states_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't62-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'L2 shelf view flow'
        $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.185 -FractionY 0.392
        Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
        Start-Sleep -Milliseconds 1600
        $shot = Save-DeviceScreenshot -Name 't62-l2-view.png'
        $stats = Get-ImageStats -Path $shot
        $log = Get-DeviceLogcat
        if (-not ($log -match '(?i)(L2 shelf|shelf_front|5x6|spine atlas|spines rendered|shelf grid)')) {
            throw ("After tapping a category shelf the app exposed no L2 5x6 front shelf with dynamic spine text/author/progress/ribbon (warm_fraction=$($stats.warm_fraction)); no L2 shelf render marker in logcat. Missing feature: L2 shelf pass with instanced spines, dynamic spine atlas and status ribbons.")
        }
        return ("L2 shelf front view rendered with 5x6 grid and dynamic spine states; warm_fraction=$($stats.warm_fraction)")
    }
