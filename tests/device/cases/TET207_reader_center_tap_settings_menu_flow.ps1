# Real-device case: TET207 reader_center_tap_settings_menu_flow
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
# Verifies the reading-page centre-30% tap opens the settings menu (font size,
# font family, import font from another directory) and that changes take effect.
Invoke-TestCase -TaskId 'TET207' -Name 'reader_center_tap_settings_menu_flow' -Body {
    $patImportBook = '\u5bfc\u5165\u56fe\u4e66'
    $patProgress = '\u8fdb\u5ea6\s*\d+\s*%'
    $patStartReading = '\u5f00\u59cb\u9605\u8bfb'
    $patReturnShelf = '\u8fd4\u56de\u4e66\u67b6'
    $patPageIndicator = '\u7b2c\s*\d+\s*/\s*\d+\s*\u9875'
    $patIndex = '\u76ee\u5f55\u7d22\u5f15'
    $patSettings = '\u9605\u8bfb\u8bbe\u7f6e'
    $patImportFont = '\u5bfc\u5165\u5b57\u4f53'
    $patFontImported = '\u5df2\u5bfc\u5165\u5b57\u4f53'
    $patSong = '^\s*\u5b8b\u4f53\s*$'
    $patDone = '^\s*\u5b8c\u6210\s*$'
    $patFontSize = '^\s*(\d+)\s*sp\s*$'

    $stamp = Get-Date -Format 'HHmmss'
    $fontName = "TET207Font_$stamp.ttf"
    $fontBase = "TET207Font_$stamp"
    $remoteFont = "/sdcard/Download/ConiLibraryTest/$fontName"
    $fontSource = @(
        'C:\Windows\Fonts\simkai.ttf',
        'C:\Windows\Fonts\simhei.ttf',
        'C:\Windows\Fonts\arial.ttf'
    ) | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    if (-not $fontSource) {
        throw 'TET207 requires a TrueType font fixture on the host (simkai.ttf/simhei.ttf/arial.ttf).'
    }
    $localFont = Join-Path $script:ArtifactDir $fontName
    Copy-Item -LiteralPath $fontSource -Destination $localFont -Force
    Invoke-AdbShell 'mkdir -p /sdcard/Download/ConiLibraryTest' | Out-Null
    Push-DeviceFile -LocalPath $localFont -RemotePath $remoteFont

    Start-AppFresh | Out-Null
    Start-Sleep -Milliseconds 900
    $hierarchy = Wait-UiMatch -TimeoutSec 6 -Name 'tet207-l1' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern '\u5e38\u7528\u4e66\u67b6')
    }
    if (-not $hierarchy.Matched) {
        throw ('L1 library chrome not ready: ' + (Get-UiLabelSummary -Hierarchy $hierarchy.Hierarchy))
    }

    # L1 -> L2 category shelf (same projected shelf group used by T61/T62).
    $shelfPoint = Get-SurfaceFractionPoint -Hierarchy $hierarchy.Hierarchy -FractionX 0.185 -FractionY 0.392
    Invoke-DeviceTap -X $shelfPoint.X -Y $shelfPoint.Y
    $l2 = Wait-UiMatch -TimeoutSec 5 -Name 'tet207-l2' -Predicate {
        param($h)
        $importNode = Find-UiLabelNode -Hierarchy $h -Pattern $patImportBook
        $spineNode = Find-UiLabelNode -Hierarchy $h -Pattern $patProgress
        return ($importNode -and $spineNode)
    }
    if (-not $l2.Matched) {
        throw ('L2 shelf has no imported book spine to open (book data/import missing): ' + (Get-UiLabelSummary -Hierarchy $l2.Hierarchy))
    }
    $spine = Find-UiLabelNode -Hierarchy $l2.Hierarchy -Pattern $patProgress
    Invoke-UiNodeTap -Node $spine | Out-Null
    $detail = Wait-UiMatch -TimeoutSec 4 -Name 'tet207-detail' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patStartReading)
    }
    if (-not $detail.Matched) {
        throw ('Tapping L2 spine did not open book detail with start-reading action: ' + (Get-UiLabelSummary -Hierarchy $detail.Hierarchy))
    }
    Invoke-UiNodeTap -Node (Find-UiLabelNode -Hierarchy $detail.Hierarchy -Pattern $patStartReading) | Out-Null

    $reader = Wait-UiMatch -TimeoutSec 10 -Name 'tet207-reader' -Predicate {
        param($h)
        $page = Find-UiLabelNode -Hierarchy $h -Pattern $patPageIndicator
        return ($null -ne $page)
    }
    if (-not $reader.Matched) {
        throw ('Reader page did not load (chapter text/pages missing): ' + (Get-UiLabelSummary -Hierarchy $reader.Hierarchy))
    }
    $readerHierarchy = $reader.Hierarchy
    $surface = Get-UiSurfaceBounds -Hierarchy $readerHierarchy
    $centerX = [int]($surface.Left + $surface.Width * 0.5)
    $centerY = [int]($surface.Top + $surface.Height * 0.5)
    $pageBefore = Save-DeviceScreenshot -Name 'tet207-reader-before-menu.png'

    # Tap the central 30% region: the index popup appears first.
    Invoke-DeviceTap -X $centerX -Y $centerY
    $indexMenu = Wait-UiMatch -TimeoutSec 3 -Name 'tet207-index' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patIndex)
    }
    if (-not $indexMenu.Matched) {
        throw ('Centre tap on the reading page did not open the book index popup: ' + (Get-UiLabelSummary -Hierarchy $indexMenu.Hierarchy))
    }
    $logOpen = Wait-ForLogMatch -Pattern 'settings menu opened via center tap' -TimeoutSec 2
    if ($logOpen -notmatch 'settings menu opened via center tap') {
        throw 'Reader did not log the centre-tap settings-menu open marker.'
    }

    # Tap the top-right gear icon (content-desc "阅读设置") to enter typography settings.
    $gear = Find-UiLabelNode -Hierarchy $indexMenu.Hierarchy -Pattern $patSettings
    if (-not $gear) {
        throw ('Book index popup exposes no settings gear icon: ' + (Get-UiLabelSummary -Hierarchy $indexMenu.Hierarchy))
    }
    Invoke-UiNodeTap -Node $gear | Out-Null
    $menu = Wait-UiMatch -TimeoutSec 3 -Name 'tet207-menu' -Predicate {
        param($h)
        $title = Find-UiLabelNode -Hierarchy $h -Pattern $patSettings
        $minus = Find-UiLabelNode -Hierarchy $h -Pattern '^A-$'
        $plus = Find-UiLabelNode -Hierarchy $h -Pattern '^A\+$'
        $import = Find-UiLabelNode -Hierarchy $h -Pattern $patImportFont
        $song = Find-UiLabelNode -Hierarchy $h -Pattern $patSong
        return ($title -and $minus -and $plus -and $import -and $song)
    }
    if (-not $menu.Matched) {
        throw ('Tapping the index gear did not open the font settings page: ' + (Get-UiLabelSummary -Hierarchy $menu.Hierarchy))
    }
    $menuShot = Save-DeviceScreenshot -Name 'tet207-reader-menu-open.png'
    $menuDiff = Compare-DeviceScreenshots -Before $pageBefore -After $menuShot
    if ($menuDiff.changed_fraction -lt 0.05) {
        throw ("Reader settings menu did not visibly change the screen: changed_fraction=$($menuDiff.changed_fraction)")
    }

    # Font size: A+ increments, A- decrements back.
    $sizeNode = Find-UiLabelNode -Hierarchy $menu.Hierarchy -Pattern $patFontSize
    if (-not ($sizeNode.Label -match $patFontSize)) {
        throw ('Cannot read current font size label: ' + $sizeNode.Label)
    }
    $sizeBefore = [int]$Matches[1]
    Invoke-UiNodeTap -Node (Find-UiLabelNode -Hierarchy $menu.Hierarchy -Pattern '^A\+$') | Out-Null
    $grown = Wait-UiMatch -TimeoutSec 2 -Name 'tet207-size-up' -Predicate {
        param($h)
        $n = Find-UiLabelNode -Hierarchy $h -Pattern $patFontSize
        if ($n -and ($n.Label -match $patFontSize)) { return ([int]$Matches[1] -eq ($sizeBefore + 1)) }
        return $false
    }
    if (-not $grown.Matched) {
        throw ("Font size did not increase after tapping A+ (started at ${sizeBefore}sp).")
    }
    Invoke-UiNodeTap -Node (Find-UiLabelNode -Hierarchy $grown.Hierarchy -Pattern '^A-$') | Out-Null
    $shrunk = Wait-UiMatch -TimeoutSec 2 -Name 'tet207-size-down' -Predicate {
        param($h)
        $n = Find-UiLabelNode -Hierarchy $h -Pattern $patFontSize
        if ($n -and ($n.Label -match $patFontSize)) { return ([int]$Matches[1] -eq $sizeBefore) }
        return $false
    }
    if (-not $shrunk.Matched) {
        throw ("Font size did not return to ${sizeBefore}sp after tapping A-.")
    }

    # Font family selection: choose Song/serif and verify logcat marker.
    Invoke-UiNodeTap -Node (Find-UiLabelNode -Hierarchy $shrunk.Hierarchy -Pattern $patSong) | Out-Null
    $logSong = Wait-ForLogMatch -Pattern 'font selected id=system:serif' -TimeoutSec 2
    if ($logSong -notmatch 'font selected id=system:serif') {
        throw 'Selecting the Song font did not log the font-selected marker.'
    }

    # Import a font from an arbitrary directory through SAF documents picker.
    $current = Get-UiHierarchy -Name 'tet207-before-import'
    $importBtn = Find-UiLabelNode -Hierarchy $current -Pattern $patImportFont
    Invoke-UiNodeTap -Node $importBtn | Out-Null
    $picker = Wait-UiMatch -TimeoutSec 5 -Name 'tet207-picker' -Predicate {
        param($h)
        return (@($h.Nodes | Where-Object { $_.Package -eq 'com.google.android.documentsui' }).Count -gt 0)
    }
    if (-not $picker.Matched) {
        throw ('Tapping import-font did not launch the system document picker: ' + $picker.Hierarchy.RootPackage)
    }

    $picked = $false
    for ($attempt = 0; $attempt -lt 12 -and -not $picked; $attempt++) {
        $pickerUi = Get-UiHierarchy -Name "tet207-picker-$attempt"
        $pickerNodes = @($pickerUi.Nodes | Where-Object { $_.Package -eq 'com.google.android.documentsui' })
        $fileNodes = @($pickerNodes | Where-Object { $_.Label -match ('^' + [regex]::Escape($fontName) + '$') -and $_.Area -gt 0 } | Sort-Object -Property Area -Descending)
        if ($fileNodes.Count -gt 0) {
            Invoke-UiNodeTap -Node $fileNodes[0] | Out-Null
            $picked = $true
            break
        }
        $inTargetFolder = @($pickerNodes | Where-Object { $_.Label -match '^Files in ConiLibraryTest$' }).Count -gt 0
        if (-not $inTargetFolder) {
            $folderNodes = @($pickerNodes | Where-Object { $_.Label -match '^ConiLibraryTest$' -and $_.Top -gt 450 -and $_.Area -gt 0 } | Sort-Object -Property Area -Descending)
            if ($folderNodes.Count -gt 0) {
                Invoke-UiNodeTap -Node $folderNodes[0] | Out-Null
                Start-Sleep -Milliseconds 900
                continue
            }
            $downloadNodes = @($pickerNodes | Where-Object { $_.Label -match '^Downloads?$' -and $_.Top -gt 450 -and $_.Area -gt 0 } | Sort-Object -Property Area -Descending)
            if ($downloadNodes.Count -gt 0) {
                Invoke-UiNodeTap -Node $downloadNodes[0] | Out-Null
                Start-Sleep -Milliseconds 900
                continue
            }
            $rootsNodes = @($pickerNodes | Where-Object { $_.Label -match 'Show roots' -and $_.Area -gt 0 } | Sort-Object -Property Area -Descending)
            if ($rootsNodes.Count -gt 0) {
                Invoke-UiNodeTap -Node $rootsNodes[0] | Out-Null
                Start-Sleep -Milliseconds 900
                continue
            }
        }
        # The fixture may be below the first screenful when earlier test runs
        # left other files in the shared Download/ConiLibraryTest folder.
        Invoke-DeviceSwipe -X1 540 -Y1 1700 -X2 540 -Y2 800 -DurationMs 350
        Start-Sleep -Milliseconds 500
    }
    if (-not $picked) {
        throw "Could not locate imported font fixture $fontName in DocumentsUI /Download/ConiLibraryTest."
    }

    $imported = Wait-UiMatch -TimeoutSec 6 -Name 'tet207-font-imported' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patFontImported)
    }
    if (-not $imported.Matched) {
        throw ('Font import did not report success in the settings menu: ' + (Get-UiLabelSummary -Hierarchy $imported.Hierarchy))
    }
    $logImport = Wait-ForLogMatch -Pattern ('font imported id=file:[^\s]+ label=' + [regex]::Escape($fontBase)) -TimeoutSec 3
    if ($logImport -notmatch ('font imported id=file:[^\s]+ label=' + [regex]::Escape($fontBase))) {
        throw "Font import log marker missing for $fontBase."
    }
    $logSelected = Wait-ForLogMatch -Pattern 'font selected id=file:' -TimeoutSec 2
    if ($logSelected -notmatch 'font selected id=file:') {
        throw 'Imported font was not auto-selected for reading.'
    }
    $importedShot = Save-DeviceScreenshot -Name 'tet207-reader-menu-imported.png'
    $importedDiff = Compare-DeviceScreenshots -Before $menuShot -After $importedShot
    if ($importedDiff.changed_fraction -lt 0.005) {
        throw ("Imported-font state did not visibly change the reader menu: changed_fraction=$($importedDiff.changed_fraction)")
    }

    # Close menu with the done button; page must be visible again and centre tap must reopen it.
    $doneNode = Find-UiLabelNode -Hierarchy $imported.Hierarchy -Pattern $patDone
    Invoke-UiNodeTap -Node $doneNode | Out-Null
    $closed = Wait-UiMatch -TimeoutSec 3 -Name 'tet207-menu-closed' -Predicate {
        param($h)
        return (-not (Find-UiLabelNode -Hierarchy $h -Pattern $patSettings) -and (Find-UiLabelNode -Hierarchy $h -Pattern $patPageIndicator))
    }
    if (-not $closed.Matched) {
        throw 'Settings menu did not close after tapping Done.'
    }
    $surface2 = Get-UiSurfaceBounds -Hierarchy $closed.Hierarchy
    Invoke-DeviceTap -X ([int]($surface2.Left + $surface2.Width * 0.5)) -Y ([int]($surface2.Top + $surface2.Height * 0.18))
    $reopened = Wait-UiMatch -TimeoutSec 3 -Name 'tet207-menu-reopen' -Predicate {
        param($h)
        return (Find-UiLabelNode -Hierarchy $h -Pattern $patIndex)
    }
    if (-not $reopened.Matched) {
        throw 'Centre tap did not reopen the reader settings menu after closing it.'
    }
    # Tap the dimmed scrim above the panel to close without paging.
    $surface3 = Get-UiSurfaceBounds -Hierarchy $reopened.Hierarchy
    Invoke-DeviceTap -X ([int]($surface3.Left + $surface3.Width * 0.5)) -Y ([int]($surface3.Top + 300))
    $scrimClosed = Wait-UiMatch -TimeoutSec 3 -Name 'tet207-menu-scrim-closed' -Predicate {
        param($h)
        return (-not (Find-UiLabelNode -Hierarchy $h -Pattern $patSettings) -and (Find-UiLabelNode -Hierarchy $h -Pattern $patPageIndicator))
    }
    if (-not $scrimClosed.Matched) {
        throw 'Tapping the scrim did not close the reader settings menu.'
    }

    $log = Get-DeviceLogcat
    $crash = Get-ForbiddenLogMatch -Log $log
    if ($crash) {
        throw "Forbidden crash/lifecycle log matched during TET207: $crash"
    }
    $crashBuffer = Get-DeviceCrashLogcat
    if ($crashBuffer -match 'FATAL EXCEPTION|com\.vplib') {
        throw 'Crash buffer contains a FATAL exception for com.vplib during TET207.'
    }

    Invoke-AdbShell "rm -f $remoteFont" | Out-Null
    return ("Reader centre tap opened settings menu; font size ${sizeBefore}sp -> $($sizeBefore + 1)sp -> ${sizeBefore}sp; selected serif; imported $fontBase from DocumentsUI and auto-applied; Done/scrim/reopen verified.")
}
