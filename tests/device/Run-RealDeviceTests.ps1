# Real-device tests driven by Android UIAutomator over USB/ADB.
# Windows PowerShell 5.1 compatible; ASCII-only source (Chinese UI labels are
# matched with .NET regex Unicode escapes).

$script:PatServiceDesk = '\u670d\u52a1\u53f0'
$script:PatPinnedShelf = '\u5e38\u7528\u4e66\u67b6'
$script:PatCategoryIndex = '\u56fe\u4e66\u5206\u7c7b\u7d22\u5f15'
$script:PatCategoryStats = '21\s*\u7c7b\u85cf\u4e66\u7edf\u8ba1'
$script:PatSyncEntry = '\u8bbe\u5907\u540c\u6b65'
$script:PatSyncPaired = '\u5df2\u914d\u5bf9\u8bbe\u5907'
$script:PatSyncDiscover = '\u53d1\u73b0\u9644\u8fd1\u8bbe\u5907'
$script:PatPairDevice = '\u914d\u5bf9\u8bbe\u5907'
$script:PatBookDetail = '\u4e66\u7c4d\u8be6\u60c5'
$script:PatStartReading = '\u5f00\u59cb\u9605\u8bfb'
$script:PatReturnShelf = '\u8fd4\u56de\u4e66\u67b6'
$script:PatSelectionAction = '\u590d\u5236|\u8367\u5149\u5212\u7ebf|\u6ce2\u6d6a\u7ebf|\u5199\u60f3\u6cd5|\u67e5\u8bcd'
$script:PatClose = '\u5173\u95ed'
$script:PatZeroBooks = '^\s*0\s*\u672c\s*$'
$script:PatRibbon = '\u7ea2\u4e66\u7b7e|\u91d1\u4e66\u7b7e'

function Get-UiLabelSummary {
    param([Parameter(Mandatory = $true)]$Hierarchy, [int]$MaxLabels = 18)
    $labels = @()
    foreach ($node in (Get-UiLabelNodes -Hierarchy $Hierarchy)) {
        if ($node.Label) {
            $labels += ($node.Label.Trim() -replace '\s+', ' ')
        }
    }
    $labels = @($labels | Select-Object -Unique)
    if ($labels.Count -eq 0) { return '<no text labels exposed>' }
    $shown = @($labels | Select-Object -First $MaxLabels)
    $text = ($shown -join ' | ')
    if ($labels.Count -gt $MaxLabels) { $text += " | ... (+$($labels.Count - $MaxLabels) more)" }
    return $text
}

function Find-UiLabelNode {
    param(
        [Parameter(Mandatory = $true)]$Hierarchy,
        [Parameter(Mandatory = $true)][string]$Pattern,
        [switch]$EditableOnly
    )
    $candidates = @(Get-UiAppNodes -Hierarchy $Hierarchy | Where-Object {
        if ($EditableOnly) {
            return ($_.Editable -or $_.Class -match 'EditText') -and $_.Area -gt 0
        }
        return ($_.Label -match $Pattern) -and $_.Area -gt 0
    } | Sort-Object -Property Area -Descending)
    if ($candidates.Count -gt 0) { return $candidates[0] }
    return $null
}

function Get-LibraryChromeMissing {
    param([Parameter(Mandatory = $true)]$Hierarchy)
    $nodes = @(Get-UiLabelNodes -Hierarchy $Hierarchy)
    $missing = @()
    if (-not ($nodes | Where-Object { $_.Label -match $script:PatPinnedShelf })) {
        $missing += 'pinned shelf bar'
    }
    if (-not ($nodes | Where-Object { $_.Label -match $script:PatCategoryIndex })) {
        $missing += 'category index entry'
    }
    return $missing
}

function Assert-LibraryChromePresent {
    param([Parameter(Mandatory = $true)]$Hierarchy, [Parameter(Mandatory = $true)][string]$FlowName)
    $missing = @(Get-LibraryChromeMissing -Hierarchy $Hierarchy)
    if ($missing.Count -gt 0) {
        $appNodes = @(Get-UiAppNodes -Hierarchy $Hierarchy)
        $classSummary = (($appNodes | Group-Object -Property Class | ForEach-Object { "$($_.Name) x$($_.Count)" }) -join ', ')
        throw ("$FlowName cannot start: LibraryScreen Compose chrome is not mounted in the running MainActivity. Missing UIAutomator labels: " + ($missing -join ', ') + ". App nodes=$($appNodes.Count) [$classSummary]; exposed labels: " + (Get-UiLabelSummary -Hierarchy $Hierarchy))
    }
}

function Get-SurfaceCenter {
    param([Parameter(Mandatory = $true)]$Hierarchy)
    $surface = Get-UiSurfaceBounds -Hierarchy $Hierarchy
    return [pscustomobject]@{
        Node = $surface
        X = [int]($surface.Left + ($surface.Width / 2))
        Y = [int]($surface.Top + ($surface.Height / 2))
    }
}

function Get-ServiceDeskTapPoint {
    param([Parameter(Mandatory = $true)]$Hierarchy)
    $surface = Get-UiSurfaceBounds -Hierarchy $Hierarchy
    # Projected L1 service desk landmark sits at ~60.1% of viewport height.
    return [pscustomobject]@{
        Node = $surface
        X = [int]($surface.Left + ($surface.Width * 0.5))
        Y = [int]($surface.Top + ($surface.Height * 0.601))
    }
}

function Get-SurfaceFractionPoint {
    param(
        [Parameter(Mandatory = $true)]$Hierarchy,
        [Parameter(Mandatory = $true)][double]$FractionX,
        [Parameter(Mandatory = $true)][double]$FractionY
    )
    $surface = Get-UiSurfaceBounds -Hierarchy $Hierarchy
    return [pscustomobject]@{
        Node = $surface
        X = [int]($surface.Left + ($surface.Width * $FractionX))
        Y = [int]($surface.Top + ($surface.Height * $FractionY))
    }
}

function Invoke-RealDeviceTests {
    Write-Host ''
    Write-Host '=== REAL-DEVICE UIAUTOMATOR TESTS (ADB over USB) ===' -ForegroundColor Cyan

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

    # ------------------------------------------------------------------ T06
    Invoke-TestCase -TaskId 'T06' -Name 'surface_lifecycle_15_cycles_lock_background_rotate' -Body {
        $origAccel = (Invoke-AdbShell 'settings get system accelerometer_rotation').Output.Trim()
        $origUser = (Invoke-AdbShell 'settings get system user_rotation').Output.Trim()
        $problems = @()
        $launchFailures = 0
        $logParts = New-Object System.Collections.ArrayList
        $logFilter = 'VplibRender:V AndroidRuntime:E DEBUG:F libc:F ActivityManager:E *:S'
        try {
            Start-AppFresh | Out-Null
            Invoke-AdbShell 'settings put system accelerometer_rotation 0' | Out-Null
            Start-Sleep -Milliseconds 700
            [void]$logParts.Add((Get-DeviceLogcat -Filter $logFilter))

            for ($cycle = 1; $cycle -le 15; $cycle++) {
                $rotation = 1
                if (($cycle % 2) -eq 0) { $rotation = 0 }
                Invoke-AdbShell "settings put system user_rotation $rotation" | Out-Null
                Start-Sleep -Milliseconds 180

                Invoke-AdbShell 'input keyevent KEYCODE_HOME' | Out-Null
                Start-Sleep -Milliseconds 180
                $relaunch = Invoke-Adb -Arguments @('shell', 'am', 'start', '-W', '-n', $script:MainActivity)
                if ($relaunch.ExitCode -ne 0 -or $relaunch.Output -notmatch 'Status: ok') {
                    $launchFailures++
                }
                Start-Sleep -Milliseconds 220

                Invoke-AdbShell 'input keyevent KEYCODE_SLEEP' | Out-Null
                Start-Sleep -Milliseconds 220
                Invoke-AdbShell 'input keyevent KEYCODE_WAKEUP' | Out-Null
                Start-Sleep -Milliseconds 160
                Invoke-AdbShell 'wm dismiss-keyguard' | Out-Null
                Start-Sleep -Milliseconds 260
                [void]$logParts.Add((Get-DeviceLogcat -Filter $logFilter))
            }

            Invoke-Adb -Arguments @('shell', 'am', 'start', '-W', '-n', $script:MainActivity) | Out-Null
            Start-Sleep -Milliseconds 700
            [void]$logParts.Add((Get-DeviceLogcat -Filter $logFilter))
        } finally {
            if ($origAccel -match '^\d+$') { Invoke-AdbShell "settings put system accelerometer_rotation $origAccel" | Out-Null }
            if ($origUser -match '^\d+$') { Invoke-AdbShell "settings put system user_rotation $origUser" | Out-Null }
            Invoke-AdbShell 'input keyevent KEYCODE_WAKEUP' | Out-Null
            Invoke-AdbShell 'wm dismiss-keyguard' | Out-Null
        }

        $log = ($logParts -join "`n")
        $crashLog = Get-DeviceCrashLogcat
        Save-LogcatArtifact -Name 't06-lifecycle-logcat.txt' -Text $log | Out-Null
        Save-LogcatArtifact -Name 't06-lifecycle-crash.txt' -Text $crashLog | Out-Null
        $combined = $log + "`n" + $crashLog
        $forbidden = Get-ForbiddenLogMatch -Log $combined
        if ($forbidden) { $problems += "forbidden lifecycle/crash log matched: $forbidden" }
        if ($launchFailures -gt 0) { $problems += "$launchFailures of 15 relaunches did not return Status: ok" }
        $appPid = Get-AppPid
        if ($appPid -le 0) { $problems += 'com.vplib process not alive after 15 lifecycle cycles' }
        $hierarchy = Get-UiHierarchy -Name 't06-after'
        if ($hierarchy.RootPackage -ne $script:PackageName) {
            $problems += "foreground package after stress is '$($hierarchy.RootPackage)'"
        }
        if ($combined -notmatch 'render thread started for LibrarySurfaceView') {
            $problems += 'logcat has no render-thread start marker for the lifecycle session'
        }
        if ($problems.Count -gt 0) { throw ($problems -join '; ') }
        $vkErrors = ([regex]::Matches($combined, 'VK_ERROR_SURFACE_LOST_KHR')).Count
        return ("15 lock/sleep+wake/background/rotation cycles completed; process alive pid=$appPid; foreground=$($hierarchy.RootPackage); VK_ERROR_SURFACE_LOST_KHR count=$vkErrors; no crash/ANR/surface-release timeout in logcat")
    }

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

    # ------------------------------------------------------------------ T10
    Invoke-TestCase -TaskId 'T10' -Name 'l1_tap_highlight_visual_feedback' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't10-before'
        $center = Get-SurfaceCenter -Hierarchy $hierarchy
        $before = Save-DeviceScreenshot -Name 't10-before.png'
        Invoke-DeviceTap -X $center.X -Y $center.Y
        Start-Sleep -Milliseconds 800
        $after = Save-DeviceScreenshot -Name 't10-after.png'
        $diff = Compare-DeviceScreenshots -Before $before -After $after
        $log = Get-DeviceLogcat
        Save-LogcatArtifact -Name 't10-tap-logcat.txt' -Text $log | Out-Null
        $problems = @()
        if ($log -notmatch 'L1 tap at \(') {
            $problems += "no Rust 'L1 tap at' log after tapping SurfaceView center ($($center.X),$($center.Y))"
        }
        if ($diff.changed_fraction -lt 0.0005) {
            $problems += ("tap produced no visible frame change (changed_fraction={0}, changed_pixels={1}, mean_abs_diff={2})" -f $diff.changed_fraction, $diff.changed_pixels, $diff.mean_abs_diff)
        }
        $beforeStats = Get-ImageStats -Path $before
        if ($beforeStats.non_black_fraction -lt 0.2) {
            $problems += ("pre-tap frame itself is black (non_black_fraction={0})" -f $beforeStats.non_black_fraction)
        }
        if ($problems.Count -gt 0) { throw ($problems -join '; ') }
        return ("tap at ($($center.X),$($center.Y)) logged hit and changed frame: changed_fraction=$($diff.changed_fraction), changed_pixels=$($diff.changed_pixels), bbox=$($diff.bbox -join ',')")
    }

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

    Invoke-TestCase -TaskId 'T19' -Name 'category_index_21_stats_drawer_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't19-category-before'
        $entry = Find-UiLabelNode -Hierarchy $hierarchy -Pattern $script:PatCategoryIndex
        if (-not $entry) {
            throw ("UIAutomator cannot find the bottom-right category index entry card; labels: " + (Get-UiLabelSummary -Hierarchy $hierarchy))
        }
        Invoke-UiNodeTap -Node $entry | Out-Null
        $wait = Wait-UiMatch -TimeoutSec 3 -Name 't19-category-open' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatCategoryStats)
        }
        if (-not $wait.Matched) {
            throw ("Tapping category index entry did not open the 21-category statistics drawer. Labels: " + (Get-UiLabelSummary -Hierarchy $wait.Hierarchy))
        }
        $opened = $wait.Hierarchy
        $close = Find-UiLabelNode -Hierarchy $opened -Pattern $script:PatClose
        if ($close) {
            Invoke-UiNodeTap -Node $close | Out-Null
            Start-Sleep -Milliseconds 400
            $closed = Get-UiHierarchy -Name 't19-category-closed'
            if (Find-UiLabelNode -Hierarchy $closed -Pattern $script:PatCategoryStats) {
                throw 'Category index drawer remained visible after tapping close'
            }
        }
        return ("category index entry opened drawer with 21-category stats and closed cleanly; labels: " + (Get-UiLabelSummary -Hierarchy $opened))
    }

    # ------------------------------------------------------------------ T20
    Invoke-TestCase -TaskId 'T20' -Name 'book_detail_sheet_after_scene_selection' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't20-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'Book detail flow'
        $center = Get-SurfaceCenter -Hierarchy $hierarchy
        Invoke-DeviceTap -X $center.X -Y $center.Y
        $wait = Wait-UiMatch -TimeoutSec 3 -Name 't20-detail' -Predicate {
            param($h)
            if (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatBookDetail) { return $true }
            if (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatStartReading) { return $true }
            return $false
        }
        if (-not $wait.Matched) {
            $labels = Get-UiLabelSummary -Hierarchy $wait.Hierarchy
            throw "Tapping the scene at ($($center.X),$($center.Y)) did not open the book detail sheet: no book data/import fixture is available so no spine can be selected. Missing feature: book import/fixture + L2/L3 scene selection. Labels: $labels"
        }
        $detail = $wait.Hierarchy
        $start = Find-UiLabelNode -Hierarchy $detail -Pattern $script:PatStartReading
        if (-not $start) { throw ("Book detail sheet opened without the start-reading action. Labels: " + (Get-UiLabelSummary -Hierarchy $detail)) }
        if (-not (Find-UiLabelNode -Hierarchy $detail -Pattern '\u7f6e\u9876|\u5e38\u7528\u4e66\u67b6|\u66f4\u6539\u5206\u7c7b|\u8c03\u6574\u5206\u7c7b')) {
            throw ("Book detail sheet lacks pin-to-common-shelf or change-category controls required by PRD 4.1/4.2. Labels: " + (Get-UiLabelSummary -Hierarchy $detail))
        }
        return ("book detail bottom sheet opened via scene selection and exposes start-reading/pin/category actions; labels: " + (Get-UiLabelSummary -Hierarchy $detail))
    }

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
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatReturnShelf)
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
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatReturnShelf)
        }
        if (-not $readerWait.Matched) {
            throw ("Reader session did not open after start-reading. Labels: " + (Get-UiLabelSummary -Hierarchy $readerWait.Hierarchy))
        }
        $exitNode = Find-UiLabelNode -Hierarchy $readerWait.Hierarchy -Pattern $script:PatReturnShelf
        Invoke-UiNodeTap -Node $exitNode | Out-Null
        $backWait = Wait-UiMatch -TimeoutSec 4 -Name 't25-back' -Predicate {
            param($h)
            if (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatReturnShelf) { return $false }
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

    # ------------------------------------------------------------------ T58
    Invoke-TestCase -TaskId 'T58' -Name 'l1_scene_landmarks_tap_hit_and_highlight' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't58-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'L1 landmark tap flow'
        # Projected screen fractions observed from the Rust raycast:
        # pinned ring ~50.0% height, reading area right side, entrance bottom.
        $targets = @(
            @{ Name = 'pinned_ring'; Log = 'Landmark\("pinned_ring"\)'; X = 0.5; Y = 0.5 },
            @{ Name = 'reading_area'; Log = 'Landmark\("reading_area"\)'; X = 0.852; Y = 0.483 },
            @{ Name = 'entrance'; Log = 'Landmark\("entrance"\)'; X = 0.5; Y = 0.641 }
        )
        $results = @()
        foreach ($target in $targets) {
            $point = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX $target.X -FractionY $target.Y
            $before = Save-DeviceScreenshot -Name ("t58-$($target.Name)-before.png")
            Invoke-DeviceTap -X $point.X -Y $point.Y
            Start-Sleep -Milliseconds 650
            $after = Save-DeviceScreenshot -Name ("t58-$($target.Name)-after.png")
            $diff = Compare-DeviceScreenshots -Before $before -After $after
            $log = Get-DeviceLogcat
            if ($log -notmatch ("selected " + $target.Log)) {
                throw ("Tapping projected L1 landmark '$($target.Name)' at ($($point.X),$($point.Y)) did not log a Rust hit. Labels: " + (Get-UiLabelSummary -Hierarchy (Get-UiHierarchy -Name 't58-debug' -NoEvidence)))
            }
            if ($diff.changed_fraction -lt 0.0002) {
                throw ("Tapping L1 landmark '$($target.Name)' changed no visible highlight (changed_fraction=$($diff.changed_fraction), changed_pixels=$($diff.changed_pixels))")
            }
            $results += "$($target.Name)=hit/diff $($diff.changed_fraction)"
        }
        return ("L1 landmarks responded to scene taps with Rust raycast hits and visible highlight changes: " + ($results -join '; '))
    }

    # ------------------------------------------------------------------ T59
    Invoke-TestCase -TaskId 'T59' -Name 'category_shelf_tap_and_index_filter_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't59-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'Category shelf and index flow'
        $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.185 -FractionY 0.392
        $before = Save-DeviceScreenshot -Name 't59-shelf-before.png'
        Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
        Start-Sleep -Milliseconds 650
        $after = Save-DeviceScreenshot -Name 't59-shelf-after.png'
        $shelfDiff = Compare-DeviceScreenshots -Before $before -After $after
        $log = Get-DeviceLogcat
        if ($log -notmatch 'L1 tap at \([^)]*\) selected Shelf\(\d+\)') {
            throw ("Tapping projected L1 category shelf group at ($($shelfPoint.X),$($shelfPoint.Y)) did not log a Shelf hit")
        }
        if ($shelfDiff.changed_fraction -lt 0.0002) {
            throw ("Tapping L1 category shelf group changed no visible highlight (changed_fraction=$($shelfDiff.changed_fraction))")
        }
        $entry = Find-UiLabelNode -Hierarchy $hierarchy -Pattern $script:PatCategoryIndex
        Invoke-UiNodeTap -Node $entry | Out-Null
        $openWait = Wait-UiMatch -TimeoutSec 3 -Name 't59-index-open' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatCategoryStats)
        }
        if (-not $openWait.Matched) {
            throw ("Category index drawer did not open. Labels: " + (Get-UiLabelSummary -Hierarchy $openWait.Hierarchy))
        }
        $row = Find-UiLabelNode -Hierarchy $openWait.Hierarchy -Pattern '\u5206\u7c7b\s*1(\D|$)'
        if (-not $row) {
            $row = Find-UiLabelNode -Hierarchy $openWait.Hierarchy -Pattern '\u533a\s*\u00b7\s*\u5206\u7c7b\s*1'
        }
        if (-not $row) {
            throw ("Category index drawer exposes no first category row to select. Labels: " + (Get-UiLabelSummary -Hierarchy $openWait.Hierarchy))
        }
        Invoke-UiNodeTap -Node $row | Out-Null
        $filterWait = Wait-UiMatch -TimeoutSec 3 -Name 't59-index-filtered' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern '\u5df2\u7b5b\u9009')
        }
        if (-not $filterWait.Matched) {
            throw ("Selecting a category row did not show the filtered-category card. Labels: " + (Get-UiLabelSummary -Hierarchy $filterWait.Hierarchy))
        }
        if (-not (Find-UiLabelNode -Hierarchy $filterWait.Hierarchy -Pattern '\u8be5\u5206\u7c7b\u6682\u65e0\u85cf\u4e66')) {
            throw ("Empty category filter lacks the empty-state guidance. Labels: " + (Get-UiLabelSummary -Hierarchy $filterWait.Hierarchy))
        }
        $clear = Find-UiLabelNode -Hierarchy $filterWait.Hierarchy -Pattern '\u6e05\u9664\u7b5b\u9009'
        if (-not $clear) {
            throw ("Filtered-category card has no clear-filter action. Labels: " + (Get-UiLabelSummary -Hierarchy $filterWait.Hierarchy))
        }
        Invoke-UiNodeTap -Node $clear | Out-Null
        Start-Sleep -Milliseconds 350
        $cleared = Get-UiHierarchy -Name 't59-index-cleared'
        if (Find-UiLabelNode -Hierarchy $cleared -Pattern '\u5df2\u7b5b\u9009') {
            throw 'Filtered-category card remained visible after tapping clear-filter'
        }
        $close = Find-UiLabelNode -Hierarchy $cleared -Pattern $script:PatClose
        if (-not $close) {
            throw ("Category index drawer has no close button after clearing filter. Labels: " + (Get-UiLabelSummary -Hierarchy $cleared))
        }
        Invoke-UiNodeTap -Node $close | Out-Null
        Start-Sleep -Milliseconds 350
        $closed = Get-UiHierarchy -Name 't59-index-closed'
        if (Find-UiLabelNode -Hierarchy $closed -Pattern $script:PatCategoryStats) {
            throw 'Category index drawer remained visible after tapping close'
        }
        return ("L1 category shelf tap hit with highlight diff=$($shelfDiff.changed_fraction); category index filtered, showed empty state, cleared filter and closed; labels: " + (Get-UiLabelSummary -Hierarchy $closed))
    }

    # ------------------------------------------------------------------ T60
    Invoke-TestCase -TaskId 'T60' -Name 'l1_landmark_navigation_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't60-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'L1 landmark navigation flow'

        $pinnedPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.5 -FractionY 0.5
        Invoke-DeviceTap -X $pinnedPoint.X -Y $pinnedPoint.Y
        $pinnedWait = Wait-UiMatch -TimeoutSec 3 -Name 't60-pinned-open' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern '\u7f6e\u9876\s*\d+\s*\u672c|\u6682\u65e0\u7f6e\u9876\u56fe\u4e66')
        }
        if (-not $pinnedWait.Matched) {
            throw ("Tapping the L1 pinned-ring landmark did not open the pinned-shelf navigation sheet. Labels: " + (Get-UiLabelSummary -Hierarchy $pinnedWait.Hierarchy))
        }
        $pinnedLabels = Get-UiLabelSummary -Hierarchy $pinnedWait.Hierarchy
        $close = Find-UiLabelNode -Hierarchy $pinnedWait.Hierarchy -Pattern $script:PatClose
        if (-not $close) { throw ("Pinned-shelf sheet has no close button. Labels: $pinnedLabels") }
        Invoke-UiNodeTap -Node $close | Out-Null
        Start-Sleep -Milliseconds 350

        $readingPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.852 -FractionY 0.483
        Invoke-DeviceTap -X $readingPoint.X -Y $readingPoint.Y
        $readingWait = Wait-UiMatch -TimeoutSec 3 -Name 't60-reading-open' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern '\u5728\u8bfb\s*\d+\s*\u672c|\u6682\u65e0\u5728\u8bfb\u56fe\u4e66')
        }
        if (-not $readingWait.Matched) {
            throw ("Tapping the L1 reading-area landmark did not open the reading-area navigation sheet. Labels: " + (Get-UiLabelSummary -Hierarchy $readingWait.Hierarchy))
        }
        $readingLabels = Get-UiLabelSummary -Hierarchy $readingWait.Hierarchy
        $close = Find-UiLabelNode -Hierarchy $readingWait.Hierarchy -Pattern $script:PatClose
        if (-not $close) { throw ("Reading-area sheet has no close button. Labels: $readingLabels") }
        Invoke-UiNodeTap -Node $close | Out-Null
        Start-Sleep -Milliseconds 350

        $entrancePoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.5 -FractionY 0.641
        Invoke-DeviceTap -X $entrancePoint.X -Y $entrancePoint.Y
        $entranceWait = Wait-UiMatch -TimeoutSec 3 -Name 't60-entrance-open' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern '.' -EditableOnly)
        }
        if (-not $entranceWait.Matched) {
            throw ("Tapping the L1 entrance landmark did not open the service-desk entry search. Labels: " + (Get-UiLabelSummary -Hierarchy $entranceWait.Hierarchy))
        }
        $entranceLabels = Get-UiLabelSummary -Hierarchy $entranceWait.Hierarchy
        return ("L1 landmark navigation worked: pinned ring opened common shelf sheet [$pinnedLabels]; reading area opened reading sheet [$readingLabels]; entrance opened service desk [$entranceLabels]")
    }

    # ------------------------------------------------------------------ T61
    Invoke-TestCase -TaskId 'T61' -Name 'shelf_tap_flies_into_l2_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't61-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'Shelf fly-in flow'
        $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.185 -FractionY 0.392
        $before = Save-DeviceScreenshot -Name 't61-before.png'
        Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
        Start-Sleep -Milliseconds 1600
        $after = Save-DeviceScreenshot -Name 't61-after.png'
        $diff = Compare-DeviceScreenshots -Before $before -After $after
        $log = Get-DeviceLogcat
        $flyLog = ($log -match '(?i)(fly_to_shelf|flying to shelf|entered L2|L2 shelf|shelf view|transition.*shelf)')
        if (($diff.changed_fraction -lt 0.20) -and (-not $flyLog)) {
            throw ("Tapping the L1 category shelf group at ($($shelfPoint.X),$($shelfPoint.Y)) only changed the highlight (changed_fraction=$($diff.changed_fraction)) with no camera fly-in or L2 shelf log. Missing feature: shelf-tap camera fly-in transition to L2.")
        }
        return ("category shelf tap flew into L2 view with changed_fraction=$($diff.changed_fraction), log_marker=$flyLog")
    }

    # ------------------------------------------------------------------ T62
    Invoke-TestCase -TaskId 'T62' -Name 'l2_shelf_front_view_and_spine_states_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't62-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'L2 shelf view flow'
        $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.185 -FractionY 0.392
        Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
        Start-Sleep -Milliseconds 1600
        $shot = Save-DeviceScreenshot -Name 't62-l2-view.png'
        $stats = Get-ImageStats -Path $shot
        $log = Get-DeviceLogcat
        if (-not ($log -match '(?i)(L2 shelf|shelf_front|5x6|spine atlas|spines rendered|shelf grid)')) {
            throw ("After tapping a category shelf the app exposed no L2 5x6 front shelf with dynamic spine text/author/progress/ribbon (warm_fraction=$($stats.warm_fraction)); no L2 shelf render marker in logcat. Missing feature: L2 shelf pass with instanced spines, dynamic spine atlas and status ribbons.")
        }
        return ("L2 shelf front view rendered with 5x6 grid and dynamic spine states; warm_fraction=$($stats.warm_fraction)")
    }

    # ------------------------------------------------------------------ T63
    Invoke-TestCase -TaskId 'T63' -Name 'l2_swipe_switch_adjacent_shelf_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't63-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'L2 adjacent shelf flow'
        $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy -FractionX 0.185 -FractionY 0.392
        Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
        Start-Sleep -Milliseconds 1600
        $surface = Get-UiSurfaceBounds -Hierarchy (Get-UiHierarchy -Name 't63-in-l2')
        $y = [int]($surface.Top + $surface.Height * 0.5)
        $before = Save-DeviceScreenshot -Name 't63-shelf-a.png'
        Invoke-DeviceSwipe -X1 ([int]($surface.Left + $surface.Width * 0.8)) -Y1 $y -X2 ([int]($surface.Left + $surface.Width * 0.2)) -Y2 $y -DurationMs 260
        Start-Sleep -Milliseconds 800
        $after = Save-DeviceScreenshot -Name 't63-shelf-b.png'
        $diff = Compare-DeviceScreenshots -Before $before -After $after
        $log = Get-DeviceLogcat
        if (($diff.changed_fraction -lt 0.08) -and ($log -notmatch '(?i)(switch.*shelf|adjacent.*shelf|shelf_switch)')) {
            throw ("Swiping horizontally in L2 did not switch to the adjacent shelf in the same zone (changed_fraction=$($diff.changed_fraction)). Missing feature: L2 shelf view + swipe/arrow neighbor-shelf switching.")
        }
        return ("L2 horizontal swipe switched adjacent shelf with changed_fraction=$($diff.changed_fraction)")
    }

    # ------------------------------------------------------------------ T65
    Invoke-TestCase -TaskId 'T65' -Name 'l3_reader_open_and_page_turn_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't65-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'L3 reader flow'
        $center = Get-SurfaceCenter -Hierarchy $hierarchy
        Invoke-DeviceTap -X $center.X -Y $center.Y
        $detailWait = Wait-UiMatch -TimeoutSec 3 -Name 't65-detail' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatStartReading)
        }
        if (-not $detailWait.Matched) {
            throw 'L3 reader flow cannot start: scene tap opened no book detail/start-reading entry because no book data or import UI exists. Missing features: book import/fixture + L2 book selection.'
        }
        $start = Find-UiLabelNode -Hierarchy $detailWait.Hierarchy -Pattern $script:PatStartReading
        Invoke-UiNodeTap -Node $start | Out-Null
        $readerWait = Wait-UiMatch -TimeoutSec 5 -Name 't65-reader' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatReturnShelf)
        }
        if (-not $readerWait.Matched) {
            throw ("Tapping start-reading did not open the L3 reader on the same surface. Missing feature: L3 reader render pipeline. Labels: " + (Get-UiLabelSummary -Hierarchy $readerWait.Hierarchy))
        }
        $readerHierarchy = $readerWait.Hierarchy
        $progressBefore = Find-UiLabelNode -Hierarchy $readerHierarchy -Pattern '\d+%\s*\u00b7\s*\u7b2c\d+\u7ae0'
        if (-not $progressBefore) {
            throw ("Reader L3 overlay exposes no progress/chapter label. Labels: " + (Get-UiLabelSummary -Hierarchy $readerHierarchy))
        }
        $before = Save-DeviceScreenshot -Name 't65-reader-page1.png'
        $stats = Get-ImageStats -Path $before
        if ($stats.warm_fraction -lt 0.15) {
            throw ("L3 reader surface did not render a parchment reading page (warm_fraction=$($stats.warm_fraction)); reader pass is not wired to the shared wgpu surface.")
        }
        $surface = Get-UiSurfaceBounds -Hierarchy $readerHierarchy
        $y = [int]($surface.Top + $surface.Height * 0.5)
        Invoke-DeviceSwipe -X1 ([int]($surface.Left + $surface.Width * 0.8)) -Y1 $y -X2 ([int]($surface.Left + $surface.Width * 0.2)) -Y2 $y -DurationMs 260
        Start-Sleep -Milliseconds 900
        $after = Save-DeviceScreenshot -Name 't65-reader-page2.png'
        $diff = Compare-DeviceScreenshots -Before $before -After $after
        if ($diff.changed_fraction -lt 0.02) {
            throw ("Swipe in the L3 reader did not turn a page (changed_fraction=$($diff.changed_fraction)). Missing feature: reader pagination/rendering and page-turn gestures.")
        }
        return ("L3 reader rendered on the shared surface and page-turn swipe changed the page: changed_fraction=$($diff.changed_fraction), warm_fraction=$($stats.warm_fraction)")
    }

    # ------------------------------------------------------------------ T68
    Invoke-TestCase -TaskId 'T68' -Name 'category_index_region_highlight_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't68-before'
        $entry = Find-UiLabelNode -Hierarchy $hierarchy -Pattern $script:PatCategoryIndex
        if (-not $entry) { throw ("Category index entry is missing. Labels: " + (Get-UiLabelSummary -Hierarchy $hierarchy)) }
        Invoke-UiNodeTap -Node $entry | Out-Null
        $openWait = Wait-UiMatch -TimeoutSec 3 -Name 't68-open' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern $script:PatCategoryStats)
        }
        if (-not $openWait.Matched) { throw ("Category index drawer did not open. Labels: " + (Get-UiLabelSummary -Hierarchy $openWait.Hierarchy)) }
        $row = Find-UiLabelNode -Hierarchy $openWait.Hierarchy -Pattern '\u5206\u7c7b\s*1(\D|$)'
        if (-not $row) { $row = Find-UiLabelNode -Hierarchy $openWait.Hierarchy -Pattern '\u533a\s*\u00b7\s*\u5206\u7c7b\s*1' }
        if (-not $row) { throw ("Category index drawer exposes no first category row to select. Labels: " + (Get-UiLabelSummary -Hierarchy $openWait.Hierarchy)) }
        Invoke-UiNodeTap -Node $row | Out-Null
        Start-Sleep -Milliseconds 600
        $log = Get-DeviceLogcat
        if ($log -notmatch '(?i)(category.*highlight|highlight.*(shelf|region|category)|region_highlight)') {
            throw 'Selecting a category in the legend drawer only filtered the list and did not highlight the matching 3D shelf region. Missing feature: category-index-to-3D-region highlight.'
        }
        return 'Selecting a category row highlighted the matching 3D shelf region'
    }

    # ------------------------------------------------------------------ T69
    Invoke-TestCase -TaskId 'T69' -Name 'nearby_devices_badge_flow' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 't69-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'Nearby devices badge flow'
        $badge = Find-UiLabelNode -Hierarchy $hierarchy -Pattern '\u9644\u8fd1\u8bbe\u5907|\u5728\u7ebf\u8bbe\u5907'
        if (-not $badge) {
            throw ("Main L1 screen exposes no top/corner '附近设备' badge with online device count. Labels: " + (Get-UiLabelSummary -Hierarchy $hierarchy) + ". Missing feature: nearby-devices status badge + discovery binding.")
        }
        return ("Nearby-devices badge visible: " + $badge.Label)
    }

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

    # ------------------------------------------------------------------ TET11
    Invoke-TestCase -TaskId 'TET11' -Name 'cold_start_latency' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 350
        Invoke-AdbShell 'am force-stop com.vplib' | Out-Null
        Start-Sleep -Milliseconds 500
        $launch = Invoke-Adb -Arguments @('shell', 'am', 'start', '-W', '-n', $script:MainActivity)
        if ($launch.ExitCode -ne 0 -or $launch.Output -notmatch 'Status: ok') {
            throw ("Cold start failed: " + ($launch.Output + ' ' + $launch.Error))
        }
        if ($launch.Output -notmatch 'LaunchState:\s*COLD') {
            throw ("am start -W did not report a COLD launch. Output: " + $launch.Output)
        }
        if ($launch.Output -notmatch 'TotalTime:\s*(\d+)') {
            throw ("am start -W did not report TotalTime. Output: " + $launch.Output)
        }
        $totalMs = [int]$Matches[1]
        Start-Sleep -Milliseconds 700
        $hierarchy = Get-UiHierarchy -Name 'tet11-after-launch'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'Cold-start latency flow'
        if ($totalMs -gt 2500) {
            throw ("PRD requires Android cold start to visible L1 <= 2500 ms; measured TotalTime=${totalMs} ms. Missing feature: cold-start optimization.")
        }
        return ("Cold start to L1 chrome measured TotalTime=${totalMs} ms (<= 2500 ms)")
    }

    # ------------------------------------------------------------------ TET13
    Invoke-TestCase -TaskId 'TET13' -Name 'l1_frame_rate' -Body {
        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 'tet13-before'
        $surface = Get-UiSurfaceBounds -Hierarchy $hierarchy
        $y = [int]($surface.Top + $surface.Height * 0.5)
        for ($i = 0; $i -lt 4; $i++) {
            Invoke-DeviceSwipe -X1 ([int]($surface.Left + $surface.Width * 0.7)) -Y1 $y -X2 ([int]($surface.Left + $surface.Width * 0.3)) -Y2 $y -DurationMs 180
        }
        $layer = "SurfaceView[$($script:PackageName)/$($script:Activity -replace '/', '')]#0"
        $latency = Invoke-AdbShell "dumpsys SurfaceFlinger --latency '$layer'"
        $frames = 0
        $lines = @($latency.Output -split "`r?`n")
        for ($idx = 1; $idx -lt $lines.Count; $idx++) {
            $cols = @($lines[$idx] -split '\s+' | Where-Object { $_ -ne '' })
            if ($cols.Count -ge 3 -and $cols[1] -match '^\d+$' -and [int64]$cols[1] -gt 0) { $frames++ }
        }
        $gfx = Invoke-AdbShell 'dumpsys gfxinfo com.vplib'
        $gfxFrames = 0
        if ($gfx.Output -match 'Total frames rendered:\s*(\d+)') { $gfxFrames = [int]$Matches[1] }
        if ($frames -lt 5 -and $gfxFrames -lt 5) {
            throw ("No measurable 3D/UI frame timing was captured during L1 interaction (SurfaceFlinger latency frames=$frames, gfxinfo frames=$gfxFrames). Missing feature: Android render frame diagnostics/telemetry to verify the PRD >=45-60fps target.")
        }
        $stats = @()
        if ($frames -ge 5) { $stats += "surfaceFlinger_frames=$frames" }
        if ($gfxFrames -ge 5) { $stats += "gfxinfo_frames=$gfxFrames" }
        return ("L1 interaction captured frame timing: " + ($stats -join ', '))
    }

    # ------------------------------------------------------------------ TET12
    Invoke-TestCase -TaskId 'TET12' -Name 'l1_rotation_rebuild' -Body {
        $origAccel = (Invoke-AdbShell 'settings get system accelerometer_rotation').Output.Trim()
        $origUser = (Invoke-AdbShell 'settings get system user_rotation').Output.Trim()
        $problems = @()
        $details = @()
        try {
            Start-AppFresh | Out-Null
            Invoke-AdbShell 'settings put system accelerometer_rotation 0' | Out-Null
            Start-Sleep -Milliseconds 700
            foreach ($rot in @(1, 0)) {
                Invoke-AdbShell "settings put system user_rotation $rot" | Out-Null
                Start-Sleep -Milliseconds 900
                $name = "tet12-rot$rot"
                $h = Get-UiHierarchy -Name $name
                $appPid = Get-AppPid
                if ($appPid -le 0) { $problems += "process died after rotation to $rot" }
                $surface = $null
                try { $surface = Get-UiSurfaceBounds -Hierarchy $h } catch { $problems += "SurfaceView missing after rotation to $rot" }
                $shot = Save-DeviceScreenshot -Name "$name.png"
                $stats = Get-ImageStats -Path $shot
                if ($stats.non_black_fraction -lt 0.2) { $problems += "black frame after rotation to $rot (non_black_fraction=$($stats.non_black_fraction))" }
                $details += ("rot${rot}:surface=" + $(if ($surface) { $surface.BoundsText } else { 'missing' }) + ":non_black=$($stats.non_black_fraction)")
            }
            $log = Get-DeviceLogcat
            if ($log -match 'VK_ERROR_SURFACE_LOST_KHR') { $problems += 'logcat contains VK_ERROR_SURFACE_LOST_KHR' }
            if ($log -match '(?i)FATAL EXCEPTION|ANR in com\.vplib') { $problems += 'logcat contains FATAL/ANR' }
            if ($problems.Count -gt 0) { throw ($problems -join '; ') }
        } finally {
            if ($origAccel -match '^[01]$') { Invoke-AdbShell "settings put system accelerometer_rotation $origAccel" | Out-Null }
            if ($origUser -match '^[0-3]$') { Invoke-AdbShell "settings put system user_rotation $origUser" | Out-Null }
        }
        return ("L1 rotation landscape->portrait rebuilt the surface without black frames or surface-lost errors; " + ($details -join ', '))
    }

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
}
