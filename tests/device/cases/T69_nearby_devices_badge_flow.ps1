# Real-device case: T69 nearby_devices_badge_flow
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T69
    Invoke-TestCase -TaskId 'T69' -Name 'nearby_devices_badge_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't69-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'Nearby devices badge flow'
        $badge = Find-UiLabelNode -Hierarchy $hierarchy -Pattern '\u9644\u8fd1\u8bbe\u5907|\u5728\u7ebf\u8bbe\u5907'
        if (-not $badge) {
            throw ("Main L1 screen exposes no top/corner '\u9644\u8fd1\u8bbe\u5907' badge with online device count. Labels: " + (Get-UiLabelSummary -Hierarchy $hierarchy) + ". Missing feature: nearby-devices status badge + discovery binding.")
        }
        return ("Nearby-devices badge visible: " + $badge.Label)
    }
