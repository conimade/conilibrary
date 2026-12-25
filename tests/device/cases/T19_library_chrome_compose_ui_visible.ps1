# Real-device case: T19 library_chrome_compose_ui_visible
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T19
    Invoke-TestCase -TaskId 'T19' -Name 'library_chrome_compose_ui_visible' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't19-chrome'
        $missing = @(Get-LibraryChromeMissing -Hierarchy $hierarchy)
        if ($missing.Count -gt 0) {
            throw ("UIAutomator hierarchy of foreground app exposes no LibraryScreen Compose chrome; missing labels: " + ($missing -join ', ') + ". Labels: " + (Get-UiLabelSummary -Hierarchy $hierarchy))
        }
        return ("LibraryScreen chrome visible via UIAutomator; labels: " + (Get-UiLabelSummary -Hierarchy $hierarchy))
    }
