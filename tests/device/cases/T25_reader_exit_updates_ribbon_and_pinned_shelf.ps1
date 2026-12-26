# Real-device case: T25 reader_exit_updates_ribbon_and_pinned_shelf
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T25
    Invoke-TestCase -TaskId 'T25' -Name 'reader_exit_updates_ribbon_and_pinned_shelf' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't25-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'Reader exit flow'
        $center = Get-SurfaceCenter -Hierarchy $hierarchy
        Invoke-DeviceTap -X $center.X -Y $center.Y
        $detailWait = Wait-UiMatch -TimeoutSec 3 -Name 't25-detail' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatStartReading)
        }
        if (-not $detailWait.Matched) {
            throw 'Book detail sheet did not open from the scene tap because the app ships no book data or import entry, so reader exit and ribbon refresh cannot be reached. Missing features: book import/fixture + L2 book selection + L3 reader + reader-exit persistence.'
        }
        $start = Find-UiLabelNode -Hierarchy $detailWait.Hierarchy -Pattern $script:PatStartReading
        Invoke-UiNodeTap -Node $start | Out-Null
        $readerWait = Wait-UiMatch -TimeoutSec 4 -Name 't25-reader' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatReaderPageIndicator)
        }
        if (-not $readerWait.Matched) {
            throw ("Reader session did not open after start-reading. Labels: " + (Get-UiLabelSummary -Hierarchy $readerWait.Hierarchy))
        }
        # Reader exits back to the shelf via a left-edge inward swipe (no top bar).
        $readerSurface = Get-UiSurfaceBounds -Hierarchy $readerWait.Hierarchy
        $swipeY = [int]($readerSurface.Top + $readerSurface.Height * 0.5)
        Invoke-DeviceSwipe -X1 ([int]($readerSurface.Left + 6)) -Y1 $swipeY -X2 ([int]($readerSurface.Left + $readerSurface.Width * 0.45)) -Y2 $swipeY -DurationMs 220
        $backWait = Wait-UiMatch -TimeoutSec 4 -Name 't25-back' -Predicate {
            param($h)
            if (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatReaderPageIndicator) { return $false }
            if (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatRibbon) { return $true }
            $zero = Find-UiLabelNode -Hierarchy $h -Pattern $script:PatZeroBooks
            $pinned = Find-UiLabelNode -Hierarchy $h -Pattern $script:PatPinnedShelf
            return ($pinned -and -not $zero)
        }
        if (-not $backWait.Matched) {
            throw ("Exiting reader returned to LibraryScreen but pinned shelf/ribbon did not update. Labels: " + (Get-UiLabelSummary -Hierarchy $backWait.Hierarchy))
        }
        return ("reader exited back to L2 and pinned shelf/ribbon refreshed; labels: " + (Get-UiLabelSummary -Hierarchy $backWait.Hierarchy))
    }
