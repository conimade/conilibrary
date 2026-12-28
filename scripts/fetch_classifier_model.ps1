param(
    [string]$Tag = "v1.0.0",
    [string]$Out = ""
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
[System.Net.ServicePointManager]::SecurityProtocol = [System.Net.SecurityProtocolType]::Tls12

$RepoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($Out)) {
    $Out = Join-Path $RepoRoot "assets\models"
} elseif (-not [System.IO.Path]::IsPathRooted($Out)) {
    $Out = Join-Path (Get-Location).Path $Out
}

$BaseUrl = "https://github.com/conimade/semantic-book-classifier-model/releases/download/$Tag"
$SumsName = "SHA256SUMS.txt"
$RequiredFiles = @("model_quantized.onnx", "tokenizer.json")

function Get-Sha256 {
    param([string]$Path)
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Read-Sums {
    param([string]$Path)
    $map = @{}
    foreach ($line in [System.IO.File]::ReadAllLines($Path)) {
        $trimmed = $line.Trim()
        if ($trimmed.Length -eq 0) { continue }
        if ($trimmed -match '^([0-9a-fA-F]{64})\s+\*?(.+)$') {
            $map[$Matches[2].Trim()] = $Matches[1].ToLowerInvariant()
        }
    }
    return $map
}

function Invoke-Download {
    param([string]$Url, [string]$Destination)
    $dir = Split-Path -Parent $Destination
    if (-not (Test-Path -LiteralPath $dir -PathType Container)) {
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
    }
    $part = $Destination + ".download.part"
    if (Test-Path -LiteralPath $part) {
        Remove-Item -LiteralPath $part -Force
    }
    Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $part
    return $part
}

if (-not (Test-Path -LiteralPath $Out -PathType Container)) {
    New-Item -ItemType Directory -Force -Path $Out | Out-Null
}

$sumsPath = Join-Path $Out $SumsName
$sumsMap = @{}

# Reuse a local SHA256SUMS.txt when it already lists every required asset;
# otherwise fetch a fresh copy from the release.
if (Test-Path -LiteralPath $sumsPath -PathType Leaf) {
    try {
        $sumsMap = Read-Sums -Path $sumsPath
    } catch {
        $sumsMap = @{}
    }
}
$haveAllSums = $true
foreach ($name in $RequiredFiles) {
    if (-not $sumsMap.ContainsKey($name)) { $haveAllSums = $false }
}
if (-not $haveAllSums) {
    try {
        $part = Invoke-Download -Url "$BaseUrl/$SumsName" -Destination $sumsPath
        Move-Item -LiteralPath $part -Destination $sumsPath -Force
        $sumsMap = Read-Sums -Path $sumsPath
    } catch {
        Write-Error "[fetch_classifier_model] failed to download ${SumsName}: $($_.Exception.Message)"
        exit 1
    }
}

foreach ($name in $RequiredFiles) {
    if (-not $sumsMap.ContainsKey($name)) {
        if (Test-Path -LiteralPath (Join-Path $Out $name)) {
            Remove-Item -LiteralPath (Join-Path $Out $name) -Force
        }
        Write-Error "[fetch_classifier_model] $SumsName is missing an entry for $name"
        exit 1
    }
}

foreach ($name in $RequiredFiles) {
    $expected = $sumsMap[$name]
    $target = Join-Path $Out $name
    if (Test-Path -LiteralPath $target -PathType Leaf) {
        $actual = Get-Sha256 -Path $target
        if ($actual -eq $expected) {
            Write-Host "[fetch_classifier_model] OK (cached) $name"
            continue
        }
        Write-Warning "[fetch_classifier_model] hash mismatch for $name, removing damaged file and re-downloading"
        Remove-Item -LiteralPath $target -Force
    }

    Write-Host "[fetch_classifier_model] downloading $name from $BaseUrl ..."
    try {
        $part = Invoke-Download -Url "$BaseUrl/$name" -Destination $target
    } catch {
        Write-Error "[fetch_classifier_model] failed to download ${name}: $($_.Exception.Message)"
        exit 1
    }

    $actual = Get-Sha256 -Path $part
    if ($actual -ne $expected) {
        Remove-Item -LiteralPath $part -Force -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $target) {
            Remove-Item -LiteralPath $target -Force -ErrorAction SilentlyContinue
        }
        Write-Error "[fetch_classifier_model] hash verification failed for $name (expected $expected, got $actual)"
        exit 1
    }

    Move-Item -LiteralPath $part -Destination $target -Force
    $finalHash = Get-Sha256 -Path $target
    if ($finalHash -ne $expected) {
        Remove-Item -LiteralPath $target -Force -ErrorAction SilentlyContinue
        Write-Error "[fetch_classifier_model] post-download verification failed for $name"
        exit 1
    }
    Write-Host "[fetch_classifier_model] OK $name ($expected)"
}

Write-Host "[fetch_classifier_model] model assets ready in $Out"
exit 0
