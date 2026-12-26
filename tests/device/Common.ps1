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
$script:PatReaderPageIndicator = '\u7b2c\s*\d+\s*/\s*\d+\s*\u9875'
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

# Builds a deterministic, valid EPUB fixture on the host for isolated SAF import tests.
function New-TestEpubFixture {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$Title,
        [string]$Author = 'E2E Author',
        [Parameter(Mandatory = $true)][string]$Token
    )
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $directory = Split-Path -Parent $Path
    if (-not (Test-Path -LiteralPath $directory)) {
        New-Item -ItemType Directory -Path $directory -Force | Out-Null
    }
    if (Test-Path -LiteralPath $Path) { Remove-Item -LiteralPath $Path -Force }
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    $escapedTitle = [System.Security.SecurityElement]::Escape($Title)
    $escapedAuthor = [System.Security.SecurityElement]::Escape($Author)
    $paragraphs = @()
    for ($i = 1; $i -le 28; $i++) {
        $paragraphs += ("<p>Paragraph {0} of {1}. This isolated fixture verifies EPUB metadata extraction, chapter pagination and page turning in the reader. Marker {2}.</p>" -f $i, $Token, $Token)
    }
    $chapter1Body = ($paragraphs[0..17] -join "`n")
    $chapter2Body = ($paragraphs[18..27] -join "`n")
    $chapter1 = @"
<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>$escapedTitle</title></head><body>
<h1>Chapter One</h1>
$chapter1Body
</body></html>
"@
    $chapter2 = @"
<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Chapter Two</title></head><body>
<h1>Chapter Two</h1>
$chapter2Body
</body></html>
"@
    $container = @"
<?xml version="1.0" encoding="utf-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>
"@
    $opf = @"
<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>$escapedTitle</dc:title>
    <dc:creator>$escapedAuthor</dc:creator>
    <dc:language>en</dc:language>
    <dc:identifier id="bookid">urn:uuid:$Token</dc:identifier>
  </metadata>
  <manifest>
    <item id="ch1" href="chapter1.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch2" href="chapter2.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="ch1"/><itemref idref="ch2"/></spine>
</package>
"@
    $entries = [ordered]@{
        'mimetype' = @('application/epub+zip', [System.IO.Compression.CompressionLevel]::NoCompression)
        'META-INF/container.xml' = @($container, [System.IO.Compression.CompressionLevel]::Optimal)
        'OEBPS/content.opf' = @($opf, [System.IO.Compression.CompressionLevel]::Optimal)
        'OEBPS/chapter1.xhtml' = @($chapter1, [System.IO.Compression.CompressionLevel]::Optimal)
        'OEBPS/chapter2.xhtml' = @($chapter2, [System.IO.Compression.CompressionLevel]::Optimal)
    }
    $zip = [System.IO.Compression.ZipFile]::Open($Path, [System.IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($name in $entries.Keys) {
            $content = [string]$entries[$name][0]
            $level = $entries[$name][1]
            $entry = $zip.CreateEntry($name, $level)
            # Fixed entry timestamps keep fixture hashes deterministic across
            # repeated test runs so imports deduplicate instead of piling up.
            $entry.LastWriteTime = [System.DateTimeOffset]::Parse('2020-01-01T00:00:00Z')
            $stream = $entry.Open()
            try {
                $bytes = $utf8.GetBytes($content)
                $stream.Write($bytes, 0, $bytes.Length)
            } finally {
                $stream.Dispose()
            }
        }
    } finally {
        $zip.Dispose()
    }
    return $Path
}

function Push-DeviceFile {
    param(
        [Parameter(Mandatory = $true)][string]$LocalPath,
        [Parameter(Mandatory = $true)][string]$RemotePath
    )
    $res = Invoke-Adb -Arguments @('push', $LocalPath, $RemotePath)
    if ($res.ExitCode -ne 0) {
        throw ("adb push failed for ${RemotePath}: " + ($res.Output -replace '\r?\n', ' | '))
    }
}
