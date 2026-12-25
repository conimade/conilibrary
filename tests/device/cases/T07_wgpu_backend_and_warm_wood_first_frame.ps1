# Real-device case: T07 wgpu_backend_and_warm_wood_first_frame
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
    # ------------------------------------------------------------------ T07
    Invoke-TestCase -TaskId 'T07' -Name 'wgpu_backend_and_warm_wood_first_frame' -Body {
        $launch = Start-AppFresh
        $log = Wait-ForLogMatch -Pattern 'presented first frame' -TimeoutSec 4
        Save-LogcatArtifact -Name 't07-render-logcat.txt' -Text $log | Out-Null
        $problems = @()
        if ($log -notmatch 'wgpu GPU backend active: (Vulkan|GLES|GL)') {
            $problems += 'logcat missing active wgpu GPU backend name'
        }
        if ($log -notmatch 'wgpu renderer initialized: backend=') {
            $problems += 'logcat missing wgpu renderer initialization'
        }
        if ($log -notmatch 'render surface ready \d+x\d+ on ') {
            $problems += 'logcat missing "render surface ready"'
        }
        if ($log -notmatch 'presented first frame') {
            $problems += 'logcat missing "presented first frame"'
        }
        $errorFatal = ($log -match 'Handling wgpu errors as fatal by default')
        if ($errorFatal) { $problems += 'logcat reports fatal wgpu error handling' }

        $shot = Save-DeviceScreenshot -Name 't07-first-frame.png'
        $stats = Get-ImageStats -Path $shot
        $statsJson = $stats | ConvertTo-Json -Compress
        Save-TextArtifact -Name 't07-first-frame-stats.json' -Content $statsJson | Out-Null
        if ($stats.non_black_fraction -lt 0.25) {
            $problems += ("first frame screenshot is not visibly rendered (non_black_fraction={0}, warm_fraction={1}, mean_rgb={2})" -f $stats.non_black_fraction, $stats.warm_fraction, ($stats.mean_rgb -join '/'))
        }
        if ($stats.warm_fraction -lt 0.15) {
            $problems += ("first frame lacks warm-wood palette coverage (warm_fraction={0})" -f $stats.warm_fraction)
        }
        if ($problems.Count -gt 0) { throw ($problems -join '; ') }

        $backend = 'unknown'
        if ($log -match 'wgpu GPU backend active: ([^|\r\n]+)') { $backend = $Matches[1].Trim() }
        return ("GPU backend=$backend; first frame rendered; screenshot non_black_fraction=$($stats.non_black_fraction) warm_fraction=$($stats.warm_fraction) center_rgb=$($stats.center_rgb -join ',')")
    }
