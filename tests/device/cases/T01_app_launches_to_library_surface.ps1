# Real-device case: T01 app_launches_to_library_surface
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T01
    Invoke-TestCase -TaskId 'T01' -Name 'app_launches_to_library_surface' -Body {
        $problems = @()
        $launch = Start-AppFresh
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't01-launch'
        $appPid = Get-AppPid
        if ($appPid -le 0) { $problems += 'com.vplib process is not alive after launch' }
        if ($hierarchy.RootPackage -ne $script:PackageName) { $problems += "foreground UIAutomator package is '$($hierarchy.RootPackage)'" }
        $surface = $null
        try {
            $surface = Get-UiSurfaceBounds -Hierarchy $hierarchy
        } catch {
            $problems += $_.Exception.Message
        }
        $rootArea = [double](($hierarchy.Nodes | Sort-Object -Property Area -Descending | Select-Object -First 1).Area)
        if ($null -eq $surface) {
            $problems += '3D SurfaceView node missing from UIAutomator hierarchy'
        } elseif ($rootArea -gt 0 -and ($surface.Area / $rootArea) -lt 0.5) {
            $problems += "SurfaceView bounds too small relative to root hierarchy: $($surface.BoundsText)"
        }
        if ($problems.Count -gt 0) { throw ($problems -join '; ') }
        return ("MainActivity launched to foreground package=$($hierarchy.RootPackage); pid=$appPid; SurfaceView bounds=$($surface.BoundsText); visible labels: " + (Get-UiLabelSummary -Hierarchy $hierarchy))
    }
