# Real-device case: T60 l1_landmark_navigation_flow
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T60
    Invoke-TestCase -TaskId 'T60' -Name 'l1_landmark_navigation_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't60-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'L1 landmark navigation flow'

        $pinnedPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.5 -FractionY 0.5
        Invoke-DeviceTap -X $pinnedPoint.X -Y $pinnedPoint.Y
        $pinnedWait = Wait-UiMatch -TimeoutSec 3 -Name 't60-pinned-open' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern '\u7f6e\u9876\s*\d+\s*\u672c|\u6682\u65e0\u7f6e\u9876\u56fe\u4e66')
        }
        if (-not $pinnedWait.Matched) {
            throw ("Tapping the L1 pinned-ring landmark did not open the pinned-shelf navigation sheet. Labels: " + (Get-UiLabelSummary -Hierarchy $pinnedWait.Hierarchy))
        }
        $pinnedLabels = Get-UiLabelSummary -Hierarchy $pinnedWait.Hierarchy
        $close = Find-UiLabelNode -Hierarchy $pinnedWait.Hierarchy -Pattern $script:PatClose
        if (-not $close) { throw ("Pinned-shelf sheet has no close button. Labels: $pinnedLabels") }
        Invoke-UiNodeTap -Node $close | Out-Null
        Start-Sleep -Milliseconds 350

        $readingPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.852 -FractionY 0.483
        Invoke-DeviceTap -X $readingPoint.X -Y $readingPoint.Y
        $readingWait = Wait-UiMatch -TimeoutSec 3 -Name 't60-reading-open' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern '\u5728\u8bfb\s*\d+\s*\u672c|\u6682\u65e0\u5728\u8bfb\u56fe\u4e66')
        }
        if (-not $readingWait.Matched) {
            throw ("Tapping the L1 reading-area landmark did not open the reading-area navigation sheet. Labels: " + (Get-UiLabelSummary -Hierarchy $readingWait.Hierarchy))
        }
        $readingLabels = Get-UiLabelSummary -Hierarchy $readingWait.Hierarchy
        $close = Find-UiLabelNode -Hierarchy $readingWait.Hierarchy -Pattern $script:PatClose
        if (-not $close) { throw ("Reading-area sheet has no close button. Labels: $readingLabels") }
        Invoke-UiNodeTap -Node $close | Out-Null
        Start-Sleep -Milliseconds 350

        $entrancePoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.5 -FractionY 0.641
        Invoke-DeviceTap -X $entrancePoint.X -Y $entrancePoint.Y
        $entranceWait = Wait-UiMatch -TimeoutSec 3 -Name 't60-entrance-open' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern '.' -EditableOnly)
        }
        if (-not $entranceWait.Matched) {
            throw ("Tapping the L1 entrance landmark did not open the service-desk entry search. Labels: " + (Get-UiLabelSummary -Hierarchy $entranceWait.Hierarchy))
        }
        $entranceLabels = Get-UiLabelSummary -Hierarchy $entranceWait.Hierarchy
        return ("L1 landmark navigation worked: pinned ring opened common shelf sheet [$pinnedLabels]; reading area opened reading sheet [$readingLabels]; entrance opened service desk [$entranceLabels]")
    }
