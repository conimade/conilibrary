# Real-device case: T65 l3_reader_open_and_page_turn_flow
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T65
    Invoke-TestCase -TaskId 'T65' -Name 'l3_reader_open_and_page_turn_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't65-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'L3 reader flow'
        $center = Get-SurfaceCenter -Hierarchy $hierarchy
        Invoke-DeviceTap -X $center.X -Y $center.Y
        $detailWait = Wait-UiMatch -TimeoutSec 3 -Name 't65-detail' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatStartReading)
        }
        if (-not $detailWait.Matched) {
            throw 'L3 reader flow cannot start: scene tap opened no book detail/start-reading entry because no book data or import UI exists. Missing features: book import/fixture + L2 book selection.'
        }
        $start = Find-UiLabelNode -Hierarchy $detailWait.Hierarchy -Pattern $script:PatStartReading
        Invoke-UiNodeTap -Node $start | Out-Null
        $readerWait = Wait-UiMatch -TimeoutSec 5 -Name 't65-reader' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatReturnShelf)
        }
        if (-not $readerWait.Matched) {
            throw ("Tapping start-reading did not open the L3 reader on the same surface. Missing feature: L3 reader render pipeline. Labels: " + (Get-UiLabelSummary -Hierarchy $readerWait.Hierarchy))
        }
        $readerHierarchy = $readerWait.Hierarchy
        $progressBefore = Find-UiLabelNode -Hierarchy $readerHierarchy -Pattern '\d+%\s*\u00b7\s*\u7b2c\d+\u7ae0'
        if (-not $progressBefore) {
            throw ("Reader L3 overlay exposes no progress/chapter label. Labels: " + (Get-UiLabelSummary -Hierarchy $readerHierarchy))
        }
        $before = Save-DeviceScreenshot -Name 't65-reader-page1.png'
        $stats = Get-ImageStats -Path $before
        if ($stats.warm_fraction -lt 0.15) {
            throw ("L3 reader surface did not render a parchment reading page (warm_fraction=$($stats.warm_fraction)); reader pass is not wired to the shared wgpu surface.")
        }
        $surface = Get-UiSurfaceBounds -Hierarchy $readerHierarchy
        $y = [int]($surface.Top + $surface.Height * 0.5)
        Invoke-DeviceSwipe -X1 ([int]($surface.Left + $surface.Width * 0.8)) -Y1 $y -X2 ([int]($surface.Left + $surface.Width * 0.2)) -Y2 $y -DurationMs 260
        Start-Sleep -Milliseconds 900
        $after = Save-DeviceScreenshot -Name 't65-reader-page2.png'
        $diff = Compare-DeviceScreenshots -Before $before -After $after
        if ($diff.changed_fraction -lt 0.02) {
            throw ("Swipe in the L3 reader did not turn a page (changed_fraction=$($diff.changed_fraction)). Missing feature: reader pagination/rendering and page-turn gestures.")
        }
        return ("L3 reader rendered on the shared surface and page-turn swipe changed the page: changed_fraction=$($diff.changed_fraction), warm_fraction=$($stats.warm_fraction)")
    }
