# Real-device case: TET45 search_result_fly_to_shelf_highlight
# Loaded automatically by tests/device/Run-RealDeviceTests.ps1.
# Covers T57: search hit -> click result -> close overlay -> navigate_to_shelf
# and highlight the matching spine in the L2 shelf view (also covers TET44).
    # ------------------------------------------------------------------ TET45
    Invoke-TestCase -TaskId 'TET45' -Name 'search_result_fly_to_shelf_highlight' -Body {
        $probeTitle = 'ServiceDeskProbe'
        $probeFile = 'ServiceDeskProbe.epub'
        $localFixture = Join-Path $script:ArtifactDir $probeFile
        New-TestEpubFixture -Path $localFixture -Title $probeTitle -Author 'E2E Author' -Token 'ServiceDeskProbeToken' | Out-Null
        Invoke-AdbShell 'mkdir -p /sdcard/Download/ConiLibraryTest' | Out-Null
        Push-DeviceFile -LocalPath $localFixture -RemotePath "/sdcard/Download/ConiLibraryTest/$probeFile"

        Start-AppFresh | Out-Null
        Start-Sleep -Milliseconds 900
        $hierarchy = Get-UiHierarchy -Name 'tet45-before'
        Assert-LibraryChromePresent -Hierarchy $hierarchy -FlowName 'Search result fly-to-shelf flow'

        $importBtn = Find-UiLabelNode -Hierarchy $hierarchy -Pattern '\u5bfc\u5165\u56fe\u4e66'
        if (-not $importBtn) {
            throw ("L1 exposes no import-books entry to load the search probe fixture. Labels: " + (Get-UiLabelSummary -Hierarchy $hierarchy))
        }
        Invoke-UiNodeTap -Node $importBtn | Out-Null
        $picker = Wait-UiMatch -TimeoutSec 6 -Name 'tet45-picker' -Predicate {
            param($h)
            return (@($h.Nodes | Where-Object { $_.Package -eq 'com.google.android.documentsui' }).Count -gt 0)
        }
        if (-not $picker.Matched) {
            throw ('Tapping import-books did not launch the system document picker: ' + $picker.Hierarchy.RootPackage)
        }

        $picked = $false
        for ($attempt = 0; $attempt -lt 14 -and -not $picked; $attempt++) {
            $pickerUi = Get-UiHierarchy -Name "tet45-picker-$attempt" -NoEvidence
            $pickerNodes = @($pickerUi.Nodes | Where-Object { $_.Package -eq 'com.google.android.documentsui' })
            $fileNodes = @($pickerNodes | Where-Object { $_.Label -match ('^' + [regex]::Escape('ServiceDeskProbe') + '(\.epub)?$') -and $_.Area -gt 0 } | Sort-Object -Property Area -Descending)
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
                $downloadNodes = @($pickerNodes | Where-Object { $_.Label -match '^Downloads?$|\u4e0b\u8f7d' -and $_.Top -gt 450 -and $_.Area -gt 0 } | Sort-Object -Property Area -Descending)
                if ($downloadNodes.Count -gt 0) {
                    Invoke-UiNodeTap -Node $downloadNodes[0] | Out-Null
                    Start-Sleep -Milliseconds 900
                    continue
                }
                $rootsNodes = @($pickerNodes | Where-Object { $_.Label -match 'Show roots|\u663e\u793a' -and $_.Area -gt 0 } | Sort-Object -Property Area -Descending)
                if ($rootsNodes.Count -gt 0) {
                    Invoke-UiNodeTap -Node $rootsNodes[0] | Out-Null
                    Start-Sleep -Milliseconds 900
                    continue
                }
            }
            Start-Sleep -Milliseconds 700
        }
        if (-not $picked) {
            throw "Could not locate search probe fixture $probeFile in DocumentsUI /Download/ConiLibraryTest."
        }

        $imported = Wait-UiMatch -TimeoutSec 12 -Name 'tet45-imported' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern '\u5df2\u5bfc\u5165|\u8df3\u8fc7\u91cd\u590d|\u5bfc\u5165\u5931\u8d25')
        }
        if (-not $imported.Matched) {
            throw ('Book import from DocumentsUI did not report a final status. Labels: ' + (Get-UiLabelSummary -Hierarchy $imported.Hierarchy))
        }

        Start-Sleep -Milliseconds 500
        $beforeService = Get-UiHierarchy -Name 'tet45-before-service'
        $tap = Get-ServiceDeskTapPoint -Hierarchy $beforeService
        Invoke-DeviceTap -X $tap.X -Y $tap.Y
        $searchOpen = Wait-UiMatch -TimeoutSec 4 -Name 'tet45-search-open' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern '.' -EditableOnly)
        }
        if (-not $searchOpen.Matched) {
            throw ('Tapping the L1 service desk did not open the search overlay. Labels: ' + (Get-UiLabelSummary -Hierarchy $searchOpen.Hierarchy))
        }
        $inputNode = Find-UiLabelNode -Hierarchy $searchOpen.Hierarchy -Pattern '.' -EditableOnly
        Invoke-UiNodeTap -Node $inputNode | Out-Null
        Invoke-AdbShell "input text $probeTitle" | Out-Null

        $resultWait = Wait-UiMatch -TimeoutSec 4 -Name 'tet45-results' -Predicate {
            param($h)
            return (Find-UiLabelNode -Hierarchy $h -Pattern ('\u627e\u5230\s*[1-9]\d*\s*\u6761\u7ed3\u679c'))
        }
        if (-not $resultWait.Matched) {
            throw ("Searching for imported title '$probeTitle' exposed no result count. Labels: " + (Get-UiLabelSummary -Hierarchy $resultWait.Hierarchy))
        }
        $resultNodes = @($resultWait.Hierarchy.Nodes | Where-Object {
            $_.Package -eq $script:PackageName -and
            $_.Label -eq $probeTitle -and
            $_.Class -notmatch 'EditText' -and
            -not $_.Editable -and
            $_.Area -gt 0
        } | Sort-Object -Property Top,Area)
        if ($resultNodes.Count -eq 0) {
            throw ("Search result count appeared but no clickable '$probeTitle' result row was exposed. Labels: " + (Get-UiLabelSummary -Hierarchy $resultWait.Hierarchy))
        }
        $beforeShot = Save-DeviceScreenshot -Name 'tet45-search-results.png'
        Invoke-UiNodeTap -Node $resultNodes[0] | Out-Null

        $navigated = Wait-UiMatch -TimeoutSec 4 -Name 'tet45-l2-after-result' -Predicate {
            param($h)
            if (Find-UiLabelNode -Hierarchy $h -Pattern '.' -EditableOnly) { return $false }
            if (Find-UiLabelNode -Hierarchy $h -Pattern '\u670d\u52a1\u53f0\s*\u00b7\s*\u5168\u5e93\u68c0\u7d22') { return $false }
            return (Find-UiLabelNode -Hierarchy $h -Pattern '\u8fd4\u56de\s*L1')
        }
        if (-not $navigated.Matched) {
            throw ("Clicking the search result did not close the overlay and enter the target L2 shelf view. Labels: " + (Get-UiLabelSummary -Hierarchy $navigated.Hierarchy))
        }
        $log = Wait-ForLogMatch -Pattern 'navigate_to_shelf shelf_id=\d+ book_id=\d+' -TimeoutSec 3
        if ($log -notmatch 'navigate_to_shelf shelf_id=\d+ book_id=\d+') {
            throw 'Clicking the search result did not call navigate_to_shelf on the Rust runtime bridge.'
        }
        $spineLog = Wait-ForLogMatch -Pattern 'spine highlight book=\d+' -TimeoutSec 2
        if ($spineLog -notmatch 'spine highlight book=\d+') {
            throw 'Clicking the search result closed the overlay and navigated but did not highlight the target spine.'
        }

        Start-Sleep -Milliseconds 850
        $afterShot = Save-DeviceScreenshot -Name 'tet45-l2-highlight.png'
        $diff = Compare-DeviceScreenshots -Before $beforeShot -After $afterShot
        if ($diff.changed_fraction -lt 0.20) {
            throw ("Search result navigation produced no clear scene change: changed_fraction=$($diff.changed_fraction)")
        }
        return ("Service desk found '$probeTitle'; result tap closed overlay, called navigate_to_shelf and highlighted the target spine in L2 (changed_fraction=$($diff.changed_fraction))")
    }
