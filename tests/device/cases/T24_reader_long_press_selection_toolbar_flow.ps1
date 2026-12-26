# Real-device case: T24 reader_long_press_selection_toolbar_flow
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T24
    Invoke-TestCase -TaskId 'T24' -Name 'reader_long_press_selection_toolbar_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't24-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'Reader selection flow'
        $center = Get-SurfaceCenter -Hierarchy $hierarchy
        Invoke-DeviceTap -X $center.X -Y $center.Y
        $detailWait = Wait-UiMatch -TimeoutSec 3 -Name 't24-detail' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatStartReading)
        }
        if (-not $detailWait.Matched) {
            throw 'Book detail sheet did not open from the scene tap because the app ships no book data or import entry, so the L3 reader selection flow cannot be reached. Missing features: book import/fixture + L2 book selection + L3 reader.'
        }
        $start = Find-UiLabelNode -Hierarchy $detailWait.Hierarchy -Pattern $script:PatStartReading
        Invoke-UiNodeTap -Node $start | Out-Null
        $readerWait = Wait-UiMatch -TimeoutSec 4 -Name 't24-reader' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatReaderPageIndicator)
        }
        if (-not $readerWait.Matched) {
            throw ("Tapping start-reading did not open the L3 reader session (missing reader exit bar). Labels: " + (Get-UiLabelSummary -Hierarchy $readerWait.Hierarchy))
        }
        $readerHierarchy = $readerWait.Hierarchy
        $surface = Get-UiSurfaceBounds -Hierarchy $readerHierarchy
        $x = [int]($surface.Left + $surface.Width * 0.5)
        $y = [int]($surface.Top + $surface.Height * 0.45)
        Invoke-AdbShell "input swipe $x $y $x $y 950" | Out-Null
        $toolbarWait = Wait-UiMatch -TimeoutSec 3 -Name 't24-toolbar' -Predicate {
            param($h)
            if (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatSelectionAction) { return $true }
            if (Find-UiLabelNode -Hierarchy $h -Pattern 'text_selection_overlay') { return $true }
            return $false
        }
        if (-not $toolbarWait.Matched) {
            throw ("Long-press at ($x,$y) in the reader exposed no selection toolbar/actions. Labels: " + (Get-UiLabelSummary -Hierarchy $toolbarWait.Hierarchy))
        }
        return ("reader opened and long-press selection exposed actions; labels: " + (Get-UiLabelSummary -Hierarchy $toolbarWait.Hierarchy))
    }
