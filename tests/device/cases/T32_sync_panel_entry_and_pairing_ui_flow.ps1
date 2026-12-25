# Real-device case: T32 sync_panel_entry_and_pairing_ui_flow
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T32
    Invoke-TestCase -TaskId 'T32' -Name 'sync_panel_entry_and_pairing_ui_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't32-before'
        $entry = Find-UiLabelNode -Hierarchy $hierarchy -Pattern $script:PatSyncEntry
        if (-not $entry) {
            throw ("UIAutomator cannot find the device-sync entry UI; labels: " + (Get-UiLabelSummary -Hierarchy $hierarchy))
        }
        Invoke-UiNodeTap -Node $entry | Out-Null
        $panelWait = Wait-UiMatch -TimeoutSec 3 -Name 't32-panel' -Predicate {
            param($h)
            if (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatSyncPaired) { return $true }
            if (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatSyncDiscover) { return $true }
            return $false
        }
        if (-not $panelWait.Matched) {
            throw ("Tapping device-sync entry did not open the sync panel. Labels: " + (Get-UiLabelSummary -Hierarchy $panelWait.Hierarchy))
        }
        $panel = $panelWait.Hierarchy
        $pair = Find-UiLabelNode -Hierarchy $panel -Pattern $script:PatPairDevice
        if (-not $pair) { throw ("Sync panel opened without pair-device action. Labels: " + (Get-UiLabelSummary -Hierarchy $panel)) }
        Invoke-UiNodeTap -Node $pair | Out-Null
        Start-Sleep -Milliseconds 450
        $pairing = Get-UiHierarchy -Name 't32-pairing'
        $pairingLabels = Get-UiLabelSummary -Hierarchy $pairing
        if (-not (Find-UiLabelNode -Hierarchy $pairing -Pattern '6\s*\u4f4d\u52a8\u6001\u914d\u5bf9\u7801|\u786e\u8ba4\u914d\u5bf9|\u626b\u63cf|\u914d\u5bf9\u7801')) {
            throw ("Pairing dialog did not expose 6-digit code/QR controls. Labels: $pairingLabels")
        }
        return ("sync panel opened from entry card with nearby-device controls and pairing dialog; labels: $pairingLabels")
    }
