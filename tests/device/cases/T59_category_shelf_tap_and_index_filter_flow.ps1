# Real-device case: T59 category_shelf_tap_and_index_filter_flow
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T59
    Invoke-TestCase -TaskId 'T59' -Name 'category_shelf_tap_and_index_filter_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't59-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'Category shelf and index flow'
        $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.185 -FractionY 0.392
        $before = Save-DeviceScreenshot -Name 't59-shelf-before.png'
        Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
        Start-Sleep -Milliseconds 650
        $after = Save-DeviceScreenshot -Name 't59-shelf-after.png'
        $shelfDiff = Compare-DeviceScreenshots -Before $before -After $after
        $log = Get-DeviceLogcat
        if ($log -notmatch 'L1 tap at \([^)]*\) selected Shelf\(\d+\)') {
            throw ("Tapping projected L1 category shelf group at ($($shelfPoint.X),$($shelfPoint.Y)) did not log a Shelf hit")
        }
        if ($shelfDiff.changed_fraction -lt 0.0002) {
            throw ("Tapping L1 category shelf group changed no visible highlight (changed_fraction=$($shelfDiff.changed_fraction))")
        }
        $entry = Find-UiLabelNode -Hierarchy $hierarchy -Pattern $script:PatCategoryIndex
        Invoke-UiNodeTap -Node $entry | Out-Null
        $openWait = Wait-UiMatch -TimeoutSec 3 -Name 't59-index-open' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatCategoryStats)
        }
        if (-not $openWait.Matched) {
            throw ("Category index drawer did not open. Labels: " + (Get-UiLabelSummary -Hierarchy $openWait.Hierarchy))
        }
        # Pick the first category row that currently has zero books so the
        # empty-state assertion does not depend on previously imported fixtures.
        $zeroCounts = @($openWait.Hierarchy.Nodes | Where-Object {
            $_.Package -eq $script:PackageName -and
            $_.Label -match '^0\s*\u672c$' -and
            $_.Area -gt 0
        })
        $row = $null
        foreach ($zero in $zeroCounts) {
            $candidate = @($openWait.Hierarchy.Nodes | Where-Object {
                $_.Package -eq $script:PackageName -and
                $_.Label -match '\u5206\u7c7b\s*\d+' -and
                $_.Area -gt 0 -and
                [math]::Abs($_.Top - $zero.Top) -lt 140
            } | Sort-Object -Property Area -Descending)
            if ($candidate.Count -gt 0) { $row = $candidate[0]; break }
        }
        if (-not $row) {
            throw ("Category index drawer exposes no empty category row to select. Labels: " + (Get-UiLabelSummary -Hierarchy $openWait.Hierarchy))
        }
        Invoke-UiNodeTap -Node $row | Out-Null
        $filterWait = Wait-UiMatch -TimeoutSec 3 -Name 't59-index-filtered' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern '\u5df2\u7b5b\u9009')
        }
        if (-not $filterWait.Matched) {
            throw ("Selecting a category row did not show the filtered-category card. Labels: " + (Get-UiLabelSummary -Hierarchy $filterWait.Hierarchy))
        }
        if (-not (Find-UiLabelNode -Hierarchy $filterWait.Hierarchy -Pattern '\u8be5\u5206\u7c7b\u6682\u65e0\u85cf\u4e66')) {
            throw ("Empty category filter lacks the empty-state guidance. Labels: " + (Get-UiLabelSummary -Hierarchy $filterWait.Hierarchy))
        }
        $clear = Find-UiLabelNode -Hierarchy $filterWait.Hierarchy -Pattern '\u6e05\u9664\u7b5b\u9009'
        if (-not $clear) {
            throw ("Filtered-category card has no clear-filter action. Labels: " + (Get-UiLabelSummary -Hierarchy $filterWait.Hierarchy))
        }
        Invoke-UiNodeTap -Node $clear | Out-Null
        Start-Sleep -Milliseconds 350
        $cleared = Get-UiHierarchy -Name 't59-index-cleared'
        if (Find-UiLabelNode -Hierarchy $cleared -Pattern '\u5df2\u7b5b\u9009') {
            throw 'Filtered-category card remained visible after tapping clear-filter'
        }
        $close = Find-UiLabelNode -Hierarchy $cleared -Pattern $script:PatClose
        if (-not $close) {
            throw ("Category index drawer has no close button after clearing filter. Labels: " + (Get-UiLabelSummary -Hierarchy $cleared))
        }
        Invoke-UiNodeTap -Node $close | Out-Null
        Start-Sleep -Milliseconds 350
        $closed = Get-UiHierarchy -Name 't59-index-closed'
        if (Find-UiLabelNode -Hierarchy $closed -Pattern $script:PatCategoryStats) {
            throw 'Category index drawer remained visible after tapping close'
        }
        return ("L1 category shelf tap hit with highlight diff=$($shelfDiff.changed_fraction); category index filtered, showed empty state, cleared filter and closed; labels: " + (Get-UiLabelSummary -Hierarchy $closed))
    }
