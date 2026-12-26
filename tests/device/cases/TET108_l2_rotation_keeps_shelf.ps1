# Real-device case: TET108 l2_rotation_keeps_shelf
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
Invoke-TestCase -TaskId 'TET108' -Name 'l2_rotation_keeps_shelf' -Body {
    $patEconomy = '\u7ecf\u6d4e\u4e0e\u7ba1\u7406'
    $patReturnL1 = '\u8fd4\u56de L1'
    $origUserRot = (Invoke-AdbShell 'cmd window user-rotation').Output.Trim()
    $origFixedRot = (Invoke-AdbShell 'cmd window fixed-to-user-rotation').Output.Trim()
    $origUser = (Invoke-AdbShell 'settings get system user_rotation').Output.Trim()
    $origAccel = (Invoke-AdbShell 'settings get system accelerometer_rotation').Output.Trim()
    try {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 'tet108-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'TET108 L2 rotation'
        $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.185 -FractionY 0.392
        Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
        $l2 = Wait-UiMatch -TimeoutSec 5 -Name 'tet108-l2' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $patReturnL1)
        }
        if (-not $l2.Matched) {
            throw ('L2 shelf did not open before rotation: ' + (Get-UiLabelSummary -Hierarchy $l2.Hierarchy))
        }
        if (-not (Find-UiLabelNode -Hierarchy $l2.Hierarchy -Pattern $patEconomy)) {
            throw ('Expected category 6 before rotation: ' + (Get-UiLabelSummary -Hierarchy $l2.Hierarchy))
        }
        Start-Sleep -Milliseconds 400
        $portrait = Save-DeviceScreenshot -Name 'tet108-l2-portrait.png'
        $portraitStats = Get-ImageStats -Path $portrait
        if ($portraitStats.non_black_fraction -lt 0.80) {
            throw ("L2 portrait frame was too dark before rotation: non_black_fraction=$($portraitStats.non_black_fraction)")
        }

        Invoke-AdbShell 'cmd window fixed-to-user-rotation enabled' | Out-Null
        Invoke-AdbShell 'cmd window user-rotation lock 1' | Out-Null
        $landStats = $null
        for ($try = 0; $try -lt 12; $try++) {
            Start-Sleep -Milliseconds 500
            $landShot = Save-DeviceScreenshot -Name 'tet108-l2-landscape.png'
            $landStats = Get-ImageStats -Path $landShot
            if ($landStats.width -gt $landStats.height) { break }
        }
        if ($landStats.width -le $landStats.height) {
            throw ("Device did not rotate to landscape: $($landStats.width)x$($landStats.height)")
        }
        $landscape = Wait-UiMatch -TimeoutSec 6 -Name 'tet108-l2-landscape-ui' -Predicate {
            param($h)
            $hasCategory = Find-UiLabelNode -Hierarchy $h -Pattern $patReturnL1
            $hasTitle = Find-UiLabelNode -Hierarchy $h -Pattern $patEconomy
            return ($hasCategory -and $hasTitle)
        }
        if (-not $landscape.Matched) {
            throw ('After rotating to landscape, L2 lost the selected category shelf: ' + (Get-UiLabelSummary -Hierarchy $landscape.Hierarchy))
        }
        Start-Sleep -Milliseconds 450
        $landShot = Save-DeviceScreenshot -Name 'tet108-l2-landscape.png'
        $landStats = Get-ImageStats -Path $landShot
        if ($landStats.width -le $landStats.height) {
            throw ("Device returned to portrait before the landscape frame was captured: $($landStats.width)x$($landStats.height)")
        }
        if ($landStats.non_black_fraction -lt 0.70) {
            throw ("L2 landscape frame was mostly black after rotation: non_black_fraction=$($landStats.non_black_fraction)")
        }
        $logLand = Wait-ForLogMatch -Pattern 'L2 shelf front view category=6' -TimeoutSec 2
        $rebuildMarkers = ([regex]::Matches($logLand, 'L2 shelf front view category=6')).Count
        if ($rebuildMarkers -lt 2) {
            throw "L2 shelf category 6 was not re-rendered after rotation (render markers=$rebuildMarkers)."
        }

        Invoke-AdbShell 'cmd window user-rotation lock 0' | Out-Null
        $restoredStats = $null
        for ($try = 0; $try -lt 12; $try++) {
            Start-Sleep -Milliseconds 500
            $restoredShot = Save-DeviceScreenshot -Name 'tet108-l2-restored.png'
            $restoredStats = Get-ImageStats -Path $restoredShot
            if ($restoredStats.width -lt $restoredStats.height) { break }
        }
        if ($restoredStats.width -ge $restoredStats.height) {
            throw ("Device did not rotate back to portrait: $($restoredStats.width)x$($restoredStats.height)")
        }
        $restored = Wait-UiMatch -TimeoutSec 6 -Name 'tet108-l2-restored-ui' -Predicate {
            param($h)
            $hasCategory = Find-UiLabelNode -Hierarchy $h -Pattern $patReturnL1
            $hasTitle = Find-UiLabelNode -Hierarchy $h -Pattern $patEconomy
            return ($hasCategory -and $hasTitle)
        }
        if (-not $restored.Matched) {
            throw ('After rotating back to portrait, L2 lost the selected category shelf: ' + (Get-UiLabelSummary -Hierarchy $restored.Hierarchy))
        }
        Start-Sleep -Milliseconds 450
        $restoredShot = Save-DeviceScreenshot -Name 'tet108-l2-restored.png'
        $restoredStats = Get-ImageStats -Path $restoredShot
        if ($restoredStats.width -ge $restoredStats.height) {
            throw ("Device rotated back to landscape before the portrait frame was captured: $($restoredStats.width)x$($restoredStats.height)")
        }
        if ($restoredStats.non_black_fraction -lt 0.80) {
            throw ("L2 portrait frame was mostly black after rotating back: non_black_fraction=$($restoredStats.non_black_fraction)")
        }
        $log = Get-DeviceLogcat
        $crashLog = Get-DeviceCrashLogcat
        $combined = $log + "`n" + $crashLog
        $forbidden = Get-ForbiddenLogMatch -Log $combined
        if ($forbidden) {
            throw "Forbidden crash/lifecycle log matched during TET108 rotation: $forbidden"
        }
        if ($combined -notmatch 'render thread started for LibrarySurfaceView') {
            throw 'Surface render thread start marker missing after rotation.'
        }
        return ("TET108 L2 kept category 6 across portrait->landscape->portrait rotation; rebuild markers=$rebuildMarkers, non_black=$($landStats.non_black_fraction)/$($restoredStats.non_black_fraction)")
    } finally {
        if ($origFixedRot) { Invoke-AdbShell "cmd window fixed-to-user-rotation $origFixedRot" | Out-Null }
        if ($origUserRot -match '^lock\s+[0-3]$') {
            Invoke-AdbShell "cmd window user-rotation $origUserRot" | Out-Null
        } elseif ($origUserRot -match '^free') {
            Invoke-AdbShell 'cmd window user-rotation free' | Out-Null
        }
        if ($origUser -match '^\d+$') { Invoke-AdbShell "settings put system user_rotation $origUser" | Out-Null }
        if ($origAccel -match '^\d+$') { Invoke-AdbShell "settings put system accelerometer_rotation $origAccel" | Out-Null }
    }
}
