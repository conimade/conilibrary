# UIAutomator hierarchy helper functions (Windows PowerShell 5.1 compatible).
#
# The suite uses the on-device `uiautomator dump` binary to obtain the Android
# accessibility/UIAutomator XML hierarchy, then parses it and drives the UI via
# ADB input commands using node bounds from that hierarchy.

function ConvertFrom-UiBounds {
    param([string]$BoundsText)
    if ($BoundsText -match '^\[(-?\d+),(-?\d+)\]\[(-?\d+),(-?\d+)\]$') {
        $left = [int]$Matches[1]
        $top = [int]$Matches[2]
        $right = [int]$Matches[3]
        $bottom = [int]$Matches[4]
        return [pscustomobject]@{
            Left   = $left
            Top    = $top
            Right  = $right
            Bottom = $bottom
            Width  = [math]::Max(0, $right - $left)
            Height = [math]::Max(0, $bottom - $top)
            Area   = [math]::Max(0, $right - $left) * [math]::Max(0, $bottom - $top)
        }
    }
    return [pscustomobject]@{ Left = 0; Top = 0; Right = 0; Bottom = 0; Width = 0; Height = 0; Area = 0 }
}

function Get-UiHierarchy {
    param(
        [string]$Name = 'ui',
        [switch]$NoEvidence
    )
    $stamp = [guid]::NewGuid().ToString('N')
    $remote = "/data/local/tmp/conilibrary_ui_$stamp.xml"
    $local = Join-Path $script:ArtifactDir ("ui-{0}-{1}.xml" -f $Name, (Get-Date -Format 'HHmmssfff'))

    $dump = Invoke-AdbShell "uiautomator dump $remote"
    if ($dump.ExitCode -ne 0 -or $dump.Output -notmatch 'dumped to') {
        throw ("uiautomator dump failed: " + ($dump.Output -replace '\r?\n', ' | '))
    }
    $pull = Invoke-Adb -Arguments @('pull', $remote, $local)
    Invoke-AdbShell "rm -f $remote" | Out-Null
    if ($pull.ExitCode -ne 0 -or -not (Test-Path -LiteralPath $local -PathType Leaf)) {
        throw ("Unable to pull UIAutomator hierarchy: " + ($pull.Output -replace '\r?\n', ' | '))
    }

    $raw = [System.IO.File]::ReadAllText($local, [System.Text.Encoding]::UTF8)
    $xml = New-Object System.Xml.XmlDocument
    $xml.LoadXml($raw)
    $nodes = @()
    $index = 0
    foreach ($node in $xml.SelectNodes('//node')) {
        $boundsText = $node.GetAttribute('bounds')
        $bounds = ConvertFrom-UiBounds -BoundsText $boundsText
        $text = $node.GetAttribute('text')
        $desc = $node.GetAttribute('content-desc')
        $label = $text
        if (-not $label) { $label = $desc }
        $nodes += [pscustomobject]@{
            Index         = $index
            Text          = $text
            ContentDesc   = $desc
            Label         = $label
            ResourceId    = $node.GetAttribute('resource-id')
            Class         = $node.GetAttribute('class')
            Package       = $node.GetAttribute('package')
            Clickable     = ($node.GetAttribute('clickable') -eq 'true')
            LongClickable = ($node.GetAttribute('long-clickable') -eq 'true')
            Focusable     = ($node.GetAttribute('focusable') -eq 'true')
            Editable      = ($node.GetAttribute('editable') -eq 'true')
            Scrollable    = ($node.GetAttribute('scrollable') -eq 'true')
            Selected      = ($node.GetAttribute('selected') -eq 'true')
            BoundsText    = $boundsText
            Left          = $bounds.Left
            Top           = $bounds.Top
            Right         = $bounds.Right
            Bottom        = $bounds.Bottom
            Width         = $bounds.Width
            Height        = $bounds.Height
            Area          = $bounds.Area
        }
        $index++
    }
    if ($nodes.Count -eq 0) { throw "UIAutomator hierarchy contains no nodes: $local" }
    $rootPackage = $nodes[0].Package
    if (-not $NoEvidence) {
        Add-Evidence $local | Out-Null
    }
    return [pscustomobject]@{
        Path        = $local
        Xml         = $xml
        Nodes       = $nodes
        RootPackage = $rootPackage
    }
}

function Get-UiAppNodes {
    param([Parameter(Mandatory = $true)]$Hierarchy)
    return @($Hierarchy.Nodes | Where-Object { $_.Package -eq $script:PackageName })
}

function Get-UiLabelNodes {
    param([Parameter(Mandatory = $true)]$Hierarchy)
    return @(Get-UiAppNodes -Hierarchy $Hierarchy | Where-Object {
        ($_.Label -and $_.Label.Trim().Length -gt 0) -or ($_.Class -match 'EditText')
    })
}

function Get-UiSurfaceBounds {
    param([Parameter(Mandatory = $true)]$Hierarchy)
    $clickable = @(Get-UiAppNodes -Hierarchy $Hierarchy | Where-Object {
        $_.Clickable -and $_.Area -gt 100000 -and $_.Width -gt 200 -and $_.Height -gt 400
    } | Sort-Object -Property Area -Descending)
    if ($clickable.Count -gt 0) { return $clickable[0] }

    # Fallback: largest app view node that is not the full-screen decor frame.
    $views = @(Get-UiAppNodes -Hierarchy $Hierarchy | Where-Object {
        $_.Area -gt 100000 -and $_.Top -gt 0
    } | Sort-Object -Property Area -Descending)
    if ($views.Count -gt 0) { return $views[0] }
    throw 'Unable to locate the 3D SurfaceView host node in the UIAutomator hierarchy.'
}

function Wait-UiMatch {
    param(
        [Parameter(Mandatory = $true)][scriptblock]$Predicate,
        [int]$TimeoutSec = 4,
        [string]$Name = 'wait'
    )
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    $last = $null
    do {
        $last = Get-UiHierarchy -Name $Name -NoEvidence
        $match = & $Predicate $last
        if ($match) {
            Add-Evidence $last.Path | Out-Null
            return [pscustomobject]@{ Matched = $true; Hierarchy = $last; Result = $match }
        }
        Start-Sleep -Milliseconds 350
    } while ((Get-Date) -lt $deadline)
    if ($last) {
        Add-Evidence $last.Path | Out-Null
    }
    return [pscustomobject]@{ Matched = $false; Hierarchy = $last; Result = $null }
}

function Invoke-UiNodeTap {
    param([Parameter(Mandatory = $true)]$Node)
    $x = [int]($Node.Left + ($Node.Width / 2))
    $y = [int]($Node.Top + ($Node.Height / 2))
    Invoke-DeviceTap -X $x -Y $y
    return [pscustomobject]@{ X = $x; Y = $y }
}
