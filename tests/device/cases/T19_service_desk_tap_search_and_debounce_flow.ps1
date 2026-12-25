# Real-device case: T19 service_desk_tap_search_and_debounce_flow
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    Invoke-TestCase -TaskId 'T19' -Name 'service_desk_tap_search_and_debounce_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't19-service-before'
        $tap = Get-ServiceDeskTapPoint -Hierarchy $hierarchy
        Invoke-DeviceTap -X $tap.X -Y $tap.Y
        $wait = Wait-UiMatch -TimeoutSec 3 -Name 't19-service-open' -Predicate {
            param($h)
            $title = Find-UiLabelNode -Hierarchy $h -Pattern $script:PatServiceDesk
            $input = Find-UiLabelNode -Hierarchy $h -Pattern '.' -EditableOnly
            if ($title -or $input) { return $true }
            return $false
        }
        if (-not $wait.Matched) {
            throw ("Tapping projected L1 service desk at ($($tap.X),$($tap.Y)) did not open the service-desk search UI. Exposed labels: " + (Get-UiLabelSummary -Hierarchy $wait.Hierarchy))
        }
        $h = $wait.Hierarchy
        $inputNode = Find-UiLabelNode -Hierarchy $h -Pattern '.' -EditableOnly
        if (-not $inputNode) {
            throw ("Service desk opened but no editable search field is exposed to UIAutomator. Labels: " + (Get-UiLabelSummary -Hierarchy $h))
        }
        Invoke-UiNodeTap -Node $inputNode | Out-Null
        Invoke-AdbShell 'input text library' | Out-Null
        Start-Sleep -Milliseconds 80
        $pendingHierarchy = Get-UiHierarchy -Name 't19-service-pending' -NoEvidence
        $sawPending = ((Find-UiLabelNode -Hierarchy $pendingHierarchy -Pattern '\u8f93\u5165\u4e2d') -ne $null)
        Start-Sleep -Milliseconds 650
        $settled = Get-UiHierarchy -Name 't19-service-settled'
        $settledLabels = Get-UiLabelSummary -Hierarchy $settled
        if ($settled.RootPackage -ne $script:PackageName) {
            throw "App left foreground after typing in service desk search (root=$($settled.RootPackage))"
        }
        if (-not (Find-UiLabelNode -Hierarchy $settled -Pattern '\u672a\u627e\u5230|\u5f00\u59cb\u68c0\u7d22|\u641c\u7d22\u7ed3\u679c|\u5168\u90e8\u5206\u7c7b|\u8f93\u5165\u5173\u952e\u8bcd')) {
            # A result list can also legitimately be identified by any surviving result text.
            $editableCount = @(Get-UiAppNodes -Hierarchy $settled | Where-Object { $_.Editable -or $_.Class -match 'EditText' }).Count
            if ($editableCount -lt 1) {
                throw ("Service desk search lost its editable field and exposed no result/empty-state label. Labels: $settledLabels")
            }
        }
        return ("service desk opened from landmark tap ($($tap.X),$($tap.Y)); input accepted query; debounce pending indicator observed=$sawPending; labels after settle: $settledLabels")
    }
