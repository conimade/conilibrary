# Real-device case: T68 category_index_region_highlight_flow
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T68
    Invoke-TestCase -TaskId 'T68' -Name 'category_index_region_highlight_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't68-before'
        $entry = Find-UiLabelNode -Hierarchy $hierarchy -Pattern $script:PatCategoryIndex
        if (-not $entry) { throw ("Category index entry is missing. Labels: " + (Get-UiLabelSummary -Hierarchy $hierarchy)) }
        Invoke-UiNodeTap -Node $entry | Out-Null
        $openWait = Wait-UiMatch -TimeoutSec 3 -Name 't68-open' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatCategoryStats)
        }
        if (-not $openWait.Matched) { throw ("Category index drawer did not open. Labels: " + (Get-UiLabelSummary -Hierarchy $openWait.Hierarchy)) }
        $row = Find-UiLabelNode -Hierarchy $openWait.Hierarchy -Pattern '\u5206\u7c7b\s*1(\D|$)'
        if (-not $row) { $row = Find-UiLabelNode -Hierarchy $openWait.Hierarchy -Pattern '\u533a\s*\u00b7\s*\u5206\u7c7b\s*1' }
        if (-not $row) { throw ("Category index drawer exposes no first category row to select. Labels: " + (Get-UiLabelSummary -Hierarchy $openWait.Hierarchy)) }
        Invoke-UiNodeTap -Node $row | Out-Null
        Start-Sleep -Milliseconds 600
        $log = Get-DeviceLogcat
        if ($log -notmatch '(?i)(category.*highlight|highlight.*(shelf|region|category)|region_highlight)') {
            throw 'Selecting a category in the legend drawer only filtered the list and did not highlight the matching 3D shelf region. Missing feature: category-index-to-3D-region highlight.'
        }
        return 'Selecting a category row highlighted the matching 3D shelf region'
    }
