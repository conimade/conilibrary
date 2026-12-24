# Real-device test harness helpers (Windows PowerShell 5.1 compatible).

$script:TestResults = New-Object System.Collections.ArrayList
$script:CurrentEvidence = New-Object System.Collections.ArrayList
$script:CurrentTaskId = ''
$script:CurrentTestName = ''
$script:TestStartedAt = $null
$script:TaskFilter = ''

function Initialize-TestRun {
    param([string]$ArtifactDir)
    $script:TestResults = New-Object System.Collections.ArrayList
    if (-not (Test-Path -LiteralPath $ArtifactDir)) {
        New-Item -ItemType Directory -Path $ArtifactDir -Force | Out-Null
    }
    $script:TestStartedAt = Get-Date
}

function Add-Evidence {
    param([string]$Path)
    if ($Path -and (Test-Path -LiteralPath $Path)) {
        [void]$script:CurrentEvidence.Add($Path)
    }
    return $Path
}

function Assert-True {
    param($Condition, [string]$Message)
    if (-not $Condition) { throw $Message }
}

function Assert-False {
    param($Condition, [string]$Message)
    if ($Condition) { throw $Message }
}

function Assert-Match {
    param([string]$Text, [string]$Pattern, [string]$Message)
    if ($null -eq $Text -or $Text -notmatch $Pattern) { throw $Message }
}

function Assert-NotMatch {
    param([string]$Text, [string]$Pattern, [string]$Message)
    if ($null -ne $Text -and $Text -match $Pattern) { throw $Message }
}

function Format-DetailLine {
    param([string]$Text)
    if (-not $Text) { return '' }
    $oneLine = ($Text -replace '\r?\n', ' | ').Trim()
    if ($oneLine.Length -gt 900) {
        return $oneLine.Substring(0, 900) + '...'
    }
    return $oneLine
}

function Invoke-TestCase {
    param(
        [string]$TaskId,
        [string]$Name,
        [scriptblock]$Body
    )

    if ($script:TaskFilter -and (("$TaskId $Name") -notmatch $script:TaskFilter)) {
        return $null
    }

    $script:CurrentTaskId = $TaskId
    $script:CurrentTestName = $Name
    $script:CurrentEvidence = New-Object System.Collections.ArrayList
    $stopwatch = [System.Diagnostics.Stopwatch]::StartNew()
    $status = 'PASS'
    $detail = ''

    try {
        $result = & $Body
        if ($null -eq $result) {
            $status = 'PASS'
        } elseif ($result -is [System.Collections.IDictionary]) {
            if ($result.Contains('Status')) { $status = [string]$result['Status'] }
            if ($result.Contains('Detail')) { $detail = [string]$result['Detail'] }
        } elseif ($result -is [string]) {
            $detail = $result
        } else {
            if ($result.PSObject.Properties.Name -contains 'Status') { $status = [string]$result.Status }
            if ($result.PSObject.Properties.Name -contains 'Detail') { $detail = [string]$result.Detail }
            if (-not $detail) { $detail = [string]$result }
        }
    } catch {
        $status = 'FAIL'
        $detail = $_.Exception.Message
    }
    $stopwatch.Stop()

    if ($status -notin @('PASS', 'FAIL', 'SKIP')) { $status = 'FAIL' }
    $evidence = @($script:CurrentEvidence)
    $record = [pscustomobject]@{
        taskId = $TaskId
        name = $Name
        status = $status
        durationMs = [int]$stopwatch.ElapsedMilliseconds
        detail = $detail
        evidence = $evidence
    }
    [void]$script:TestResults.Add($record)

    $color = 'Green'
    if ($status -eq 'FAIL') { $color = 'Red' }
    elseif ($status -eq 'SKIP') { $color = 'Yellow' }
    Write-Host ("[{0}] {1} {2} ({3} ms)" -f $status, $TaskId, $Name, $record.durationMs) -ForegroundColor $color
    if ($detail) {
        Write-Host ("       -> " + (Format-DetailLine $detail)) -ForegroundColor DarkGray
    }
    if ($evidence.Count -gt 0) {
        Write-Host ("       evidence: " + ($evidence -join ', ')) -ForegroundColor DarkGray
    }
    return $record
}

function Save-TextArtifact {
    param([string]$Name, [string]$Content)
    $path = Join-Path $script:ArtifactDir $Name
    $encoding = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($path, [string]$Content, $encoding)
    Add-Evidence $path | Out-Null
    return $path
}

function Save-TestReport {
    param(
        [string]$ArtifactDir,
        $DeviceInfo,
        [string]$SuiteName = 'ConiLibrary real-device UIAutomator suite'
    )

    $passed = @($script:TestResults | Where-Object { $_.status -eq 'PASS' }).Count
    $failed = @($script:TestResults | Where-Object { $_.status -eq 'FAIL' }).Count
    $skipped = @($script:TestResults | Where-Object { $_.status -eq 'SKIP' }).Count
    $finishedAt = Get-Date

    $summary = [pscustomobject]@{
        suite = $SuiteName
        startedAt = $script:TestStartedAt.ToString('o')
        finishedAt = $finishedAt.ToString('o')
        durationSeconds = [math]::Round(($finishedAt - $script:TestStartedAt).TotalSeconds, 2)
        device = $DeviceInfo
        totals = [pscustomobject]@{
            total = $script:TestResults.Count
            passed = $passed
            failed = $failed
            skipped = $skipped
        }
        results = @($script:TestResults)
    }

    $jsonPath = Join-Path $ArtifactDir 'results.json'
    $json = $summary | ConvertTo-Json -Depth 8
    $encoding = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($jsonPath, $json, $encoding)

    $lines = New-Object System.Collections.ArrayList
    [void]$lines.Add("Suite: $SuiteName")
    [void]$lines.Add("Device: $($DeviceInfo.model) ($($DeviceInfo.serial)), Android $($DeviceInfo.release) / SDK $($DeviceInfo.sdk), $($DeviceInfo.resolution)")
    [void]$lines.Add("Artifacts: $ArtifactDir")
    [void]$lines.Add('')
    foreach ($item in $script:TestResults) {
        [void]$lines.Add(("[{0}] {1} {2} ({3} ms)" -f $item.status, $item.taskId, $item.name, $item.durationMs))
        if ($item.detail) { [void]$lines.Add("    " + $item.detail) }
        foreach ($ev in $item.evidence) { [void]$lines.Add("    evidence: $ev") }
    }
    [void]$lines.Add('')
    [void]$lines.Add(("TOTAL: {0}  PASS: {1}  FAIL: {2}  SKIP: {3}" -f $script:TestResults.Count, $passed, $failed, $skipped))
    $summaryPath = Join-Path $ArtifactDir 'summary.txt'
    [System.IO.File]::WriteAllText($summaryPath, ($lines -join "`r`n"), $encoding)

    Write-Host ''
    Write-Host ("TOTAL: {0}  PASS: {1}  FAIL: {2}  SKIP: {3}" -f $script:TestResults.Count, $passed, $failed, $skipped) -ForegroundColor Cyan
    if ($failed -gt 0) {
        Write-Host ("FAILED: " + (($script:TestResults | Where-Object { $_.status -eq 'FAIL' } | ForEach-Object { $_.taskId }) -join ', ')) -ForegroundColor Red
    }
    Write-Host "Report: $summaryPath"
    Write-Host "JSON  : $jsonPath"
    return $summary
}
