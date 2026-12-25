# Real-device case: T70 sync_pairing_local_code_flow
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T70
    Invoke-TestCase -TaskId 'T70' -Name 'sync_pairing_local_code_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't70-before'
        $entry = Find-UiLabelNode -Hierarchy $hierarchy -Pattern $script:PatSyncEntry
        if (-not $entry) { throw ("Device-sync entry is missing. Labels: " + (Get-UiLabelSummary -Hierarchy $hierarchy)) }
        Invoke-UiNodeTap -Node $entry | Out-Null
        $panelWait = Wait-UiMatch -TimeoutSec 3 -Name 't70-panel' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatSyncDiscover)
        }
        if (-not $panelWait.Matched) { throw ("Sync panel did not open. Labels: " + (Get-UiLabelSummary -Hierarchy $panelWait.Hierarchy)) }
        $pair = Find-UiLabelNode -Hierarchy $panelWait.Hierarchy -Pattern $script:PatPairDevice
        if (-not $pair) { throw ("Sync panel has no pair-device action. Labels: " + (Get-UiLabelSummary -Hierarchy $panelWait.Hierarchy)) }
        Invoke-UiNodeTap -Node $pair | Out-Null
        Start-Sleep -Milliseconds 500
        $pairing = Get-UiHierarchy -Name 't70-pairing'
        $localCode = Find-UiLabelNode -Hierarchy $pairing -Pattern '\u672c\u673a\u914d\u5bf9\u7801'
        $codeDigits = Find-UiLabelNode -Hierarchy $pairing -Pattern '^\s*\d{6}\s*$'
        if (-not $localCode -or -not $codeDigits) {
            throw ("Pairing dialog does not show this device's dynamic 6-digit pairing code. Labels: " + (Get-UiLabelSummary -Hierarchy $pairing) + ". Missing feature: Rust sync security/discovery wired to the Compose sync panel (local pairing code + transport).")
        }
        return ("Pairing dialog shows local 6-digit pairing code: " + $codeDigits.Label)
    }
