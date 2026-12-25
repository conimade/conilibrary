# Real-device case: T19 category_index_21_stats_drawer_flow
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    Invoke-TestCase -TaskId 'T19' -Name 'category_index_21_stats_drawer_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't19-category-before'
        $entry = Find-UiLabelNode -Hierarchy $hierarchy -Pattern $script:PatCategoryIndex
        if (-not $entry) {
            throw ("UIAutomator cannot find the bottom-right category index entry card; labels: " + (Get-UiLabelSummary -Hierarchy $hierarchy))
        }
        Invoke-UiNodeTap -Node $entry | Out-Null
        $wait = Wait-UiMatch -TimeoutSec 3 -Name 't19-category-open' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatCategoryStats)
        }
        if (-not $wait.Matched) {
            throw ("Tapping category index entry did not open the 21-category statistics drawer. Labels: " + (Get-UiLabelSummary -Hierarchy $wait.Hierarchy))
        }
        $opened = $wait.Hierarchy
        $close = Find-UiLabelNode -Hierarchy $opened -Pattern $script:PatClose
        if ($close) {
            Invoke-UiNodeTap -Node $close | Out-Null
            Start-Sleep -Milliseconds 400
            $closed = Get-UiHierarchy -Name 't19-category-closed'
            if (Find-UiLabelNode -Hierarchy $closed -Pattern $script:PatCategoryStats) {
                throw 'Category index drawer remained visible after tapping close'
            }
        }
        return ("category index entry opened drawer with 21-category stats and closed cleanly; labels: " + (Get-UiLabelSummary -Hierarchy $opened))
    }
