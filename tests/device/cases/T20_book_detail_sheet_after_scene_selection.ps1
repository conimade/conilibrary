# Real-device case: T20 book_detail_sheet_after_scene_selection
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T20
    Invoke-TestCase -TaskId 'T20' -Name 'book_detail_sheet_after_scene_selection' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't20-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'Book detail flow'
        $center = Get-SurfaceCenter -Hierarchy $hierarchy
        Invoke-DeviceTap -X $center.X -Y $center.Y
        $wait = Wait-UiMatch -TimeoutSec 3 -Name 't20-detail' -Predicate {
            param($h)
            if (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatBookDetail) { return $true }
            if (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatStartReading) { return $true }
            return $false
        }
        if (-not $wait.Matched) {
            $labels = Get-UiLabelSummary -Hierarchy $wait.Hierarchy
            throw "Tapping the scene at ($($center.X),$($center.Y)) did not open the book detail sheet: no book data/import fixture is available so no spine can be selected. Missing feature: book import/fixture + L2/L3 scene selection. Labels: $labels"
        }
        $detail = $wait.Hierarchy
        $start = Find-UiLabelNode -Hierarchy $detail -Pattern $script:PatStartReading
        if (-not $start) { throw ("Book detail sheet opened without the start-reading action. Labels: " + (Get-UiLabelSummary -Hierarchy $detail)) }
        if (-not (Find-UiLabelNode -Hierarchy $detail -Pattern '\u7f6e\u9876|\u5e38\u7528\u4e66\u67b6|\u66f4\u6539\u5206\u7c7b|\u8c03\u6574\u5206\u7c7b')) {
            throw ("Book detail sheet lacks pin-to-common-shelf or change-category controls required by PRD 4.1/4.2. Labels: " + (Get-UiLabelSummary -Hierarchy $detail))
        }
        return ("book detail bottom sheet opened via scene selection and exposes start-reading/pin/category actions; labels: " + (Get-UiLabelSummary -Hierarchy $detail))
    }
