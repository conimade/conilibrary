# ADB / device helper functions (Windows PowerShell 5.1 compatible).

$script:AdbPath = $null
$script:DeviceId = $null
$script:RepoRoot = $null
$script:ArtifactDir = $null
$script:PackageName = 'com.vplib'
$script:MainActivity = 'com.vplib/.MainActivity'
$script:PythonExe = $null
$script:ImageHelper = $null

$script:ForbiddenLifecyclePatterns = @(
    'VK_ERROR_SURFACE_LOST_KHR',
    'surfaceDestroyed returning after timeout',
    'did not stop before nativeDestroy timeout',
    'timed out after .* waiting for render thread to release ANativeWindow',
    'FATAL EXCEPTION',
    'Fatal signal \d+',
    'ANR in com\.vplib',
    'ANR in com\.vplib'
)

function Resolve-AdbPath {
    $candidates = @()
    if ($env:ANDROID_HOME) { $candidates += (Join-Path $env:ANDROID_HOME 'platform-tools\adb.exe') }
    if ($env:ANDROID_SDK_ROOT) { $candidates += (Join-Path $env:ANDROID_SDK_ROOT 'platform-tools\adb.exe') }
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Leaf)) { return $candidate }
    }
    $cmd = Get-Command adb.exe -ErrorAction SilentlyContinue
    if (-not $cmd) { $cmd = Get-Command adb -ErrorAction SilentlyContinue }
    if ($cmd -and $cmd.Source) { return $cmd.Source }
    throw 'adb not found. Install Android platform-tools or set ANDROID_HOME.'
}

function Resolve-PythonWithPillow {
    $cmd = Get-Command python.exe -ErrorAction SilentlyContinue
    if (-not $cmd) { $cmd = Get-Command python -ErrorAction SilentlyContinue }
    if (-not $cmd -or -not $cmd.Source) { throw 'python not found in PATH; Python 3 + Pillow is required for screenshot checks.' }
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $probe = & $cmd.Source -c "import PIL, sys; print(PIL.__version__)" 2>&1
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prev
    }
    if ($code -ne 0) { throw ('Pillow is not available for Python: ' + (($probe | ForEach-Object { "$_" }) -join ' ')) }
    return $cmd.Source
}

function Invoke-Adb {
    param([Parameter(Mandatory = $true)][string[]]$Arguments)
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $raw = & $script:AdbPath -s $script:DeviceId @Arguments 2>&1
        $exitCode = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prev
    }
    $lines = @()
    foreach ($line in $raw) { $lines += ("$line") }
    return [pscustomobject]@{
        ExitCode = [int]$exitCode
        Output   = ($lines -join "`n")
    }
}

function Invoke-AdbShell {
    param([Parameter(Mandatory = $true)][string]$Command)
    return Invoke-Adb -Arguments @('shell', $Command)
}

function Get-AdbDevices {
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $raw = & $script:AdbPath devices -l 2>&1
        $exitCode = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prev
    }
    if ($exitCode -ne 0) { throw ('adb devices failed: ' + (($raw | ForEach-Object { "$_" }) -join ' ')) }
    $devices = @()
    foreach ($line in $raw) {
        $text = "$line"
        if ($text -match '^(\S+)\s+(device|offline|unauthorized|recovery|sideload|bootloader|no permissions)\b(.*)$') {
            $devices += [pscustomobject]@{
                Serial = $Matches[1]
                State  = $Matches[2]
                Extra  = $Matches[3].Trim()
            }
        }
    }
    return @($devices)
}

function Initialize-DeviceContext {
    param(
        [Parameter(Mandatory = $true)][string]$RepoRoot,
        [Parameter(Mandatory = $true)][string]$ArtifactDir,
        [string]$DeviceId = '',
        [string]$Package = 'com.vplib',
        [string]$Activity = 'com.vplib/.MainActivity'
    )

    $script:RepoRoot = $RepoRoot
    $script:ArtifactDir = $ArtifactDir
    $script:PackageName = $Package
    $script:MainActivity = $Activity
    $script:AdbPath = Resolve-AdbPath
    $script:PythonExe = Resolve-PythonWithPillow
    $script:ImageHelper = Join-Path $RepoRoot 'tests\helpers\image_analysis.py'
    if (-not (Test-Path -LiteralPath $script:ImageHelper -PathType Leaf)) {
        throw "Image helper not found: $($script:ImageHelper)"
    }

    $devices = @(Get-AdbDevices)
    $online = @($devices | Where-Object { $_.State -eq 'device' })
    if ($DeviceId) {
        $selected = @($devices | Where-Object { $_.Serial -eq $DeviceId })
        if ($selected.Count -eq 0) { throw "ADB device '$DeviceId' not found. Connected: $((($devices | ForEach-Object { $_.Serial + ':' + $_.State }) -join ', '))" }
        if ($selected[0].State -ne 'device') { throw "ADB device '$DeviceId' is in state '$($selected[0].State)', expected 'device'." }
        $script:DeviceId = $DeviceId
    } else {
        if ($online.Count -eq 0) { throw 'No online ADB device found. Connect the phone over USB and authorize USB debugging.' }
        $script:DeviceId = $online[0].Serial
    }

    $state = (Invoke-Adb -Arguments @('get-state')).Output.Trim()
    if ($state -ne 'device') { throw "ADB device $($script:DeviceId) is not online (state=$state)." }

    # Safety: never attempt to unlock a device with a secure keyguard.
    $policy = (Invoke-AdbShell 'dumpsys window policy').Output
    if ($policy -match '(?m)^\s*secure=true\s*$' -and $policy -match '(?m)^\s*showing=true\s*$') {
        throw 'Device is showing a secure keyguard lock screen. Unlock it manually once before running tests.'
    }
    if ($policy -match '(?m)^\s*showing=true\s*$') {
        Invoke-AdbShell 'input keyevent KEYCODE_WAKEUP' | Out-Null
        Invoke-AdbShell 'wm dismiss-keyguard' | Out-Null
        Start-Sleep -Milliseconds 350
    } elseif ($policy -match '(?m)^\s*mScreenOn=false\s*$') {
        Invoke-AdbShell 'input keyevent KEYCODE_WAKEUP' | Out-Null
        Start-Sleep -Milliseconds 350
    }

    $packageDump = (Invoke-AdbShell "dumpsys package $Package").Output
    if ($packageDump -notmatch 'Package \[' + [regex]::Escape($Package) + '\]') {
        throw "Package $Package is not installed on $($script:DeviceId)."
    }
    if ($packageDump -notmatch 'versionName=') {
        throw "Package $Package is installed but dumpsys metadata could not be parsed."
    }

    $model = (Invoke-AdbShell 'getprop ro.product.model').Output.Trim()
    $release = (Invoke-AdbShell 'getprop ro.build.version.release').Output.Trim()
    $sdk = (Invoke-AdbShell 'getprop ro.build.version.sdk').Output.Trim()
    $abi = (Invoke-AdbShell 'getprop ro.product.cpu.abi').Output.Trim()
    $size = ((Invoke-AdbShell 'wm size').Output -replace '\s+', ' ').Trim()
    $density = ((Invoke-AdbShell 'wm density').Output -replace '\s+', ' ').Trim()
    $deviceCount = @(Get-AdbDevices | Where-Object { $_.State -eq 'device' }).Count

    $info = [pscustomobject]@{
        serial = $script:DeviceId
        model = $model
        release = $release
        sdk = $sdk
        abi = $abi
        resolution = $size
        density = $density
        package = $Package
        onlineDeviceCount = $deviceCount
    }
    $infoPath = Join-Path $ArtifactDir 'device-info.json'
    $encoding = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($infoPath, ($info | ConvertTo-Json -Depth 4), $encoding)
    return $info
}

function Start-AppFresh {
    Invoke-AdbShell "am force-stop $($script:PackageName)" | Out-Null
    # Dismiss any lingering system picker/dialog window so the app launch is
    # guaranteed to own the foreground even after a previous test failed.
    Invoke-AdbShell 'am force-stop com.google.android.documentsui' | Out-Null
    Invoke-AdbShell 'input keyevent 3' | Out-Null
    Start-Sleep -Milliseconds 300
    Invoke-Adb -Arguments @('logcat', '-c') | Out-Null
    Invoke-Adb -Arguments @('logcat', '-b', 'crash', '-c') | Out-Null
    $launch = Invoke-Adb -Arguments @('shell', 'am', 'start', '-W', '-n', $script:MainActivity)
    if ($launch.ExitCode -ne 0 -or $launch.Output -notmatch 'Status: ok') {
        throw ("Failed to launch $($script:MainActivity): " + ($launch.Output -replace '\r?\n', ' | '))
    }
    Start-Sleep -Milliseconds 700
    return $launch
}

function Get-DeviceLogcat {
    param([string]$Filter = '')
    $adbArgs = @('logcat', '-d', '-v', 'time')
    if ($Filter) {
        foreach ($part in ($Filter -split '\s+')) {
            if ($part) { $adbArgs += $part }
        }
    }
    return (Invoke-Adb -Arguments $adbArgs).Output
}

function Get-DeviceCrashLogcat {
    return (Invoke-Adb -Arguments @('logcat', '-b', 'crash', '-d', '-v', 'time')).Output
}

function Get-AppPid {
    $res = Invoke-AdbShell "pidof $($script:PackageName)"
    $pidText = (($res.Output -split '\s+') | Where-Object { $_ -match '^\d+$' } | Select-Object -First 1)
    if ($pidText) { return [int]$pidText }
    return 0
}

function Save-LogcatArtifact {
    param(
        [Parameter(Mandatory = $true)][string]$Name,
        [string]$Text = ''
    )
    if (-not $Text) { $Text = Get-DeviceLogcat }
    return (Save-TextArtifact -Name $Name -Content $Text)
}

function Wait-ForLogMatch {
    param([string]$Pattern, [int]$TimeoutSec = 5)
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    $log = ''
    do {
        $log = Get-DeviceLogcat
        if ($log -match $Pattern) { return $log }
        Start-Sleep -Milliseconds 300
    } while ((Get-Date) -lt $deadline)
    return $log
}

function Get-ForbiddenLogMatch {
    param([string]$Log)
    foreach ($pattern in $script:ForbiddenLifecyclePatterns) {
        if ($Log -match $pattern) { return $pattern }
    }
    return $null
}

function Save-DeviceScreenshot {
    param([Parameter(Mandatory = $true)][string]$Name)
    $remote = '/data/local/tmp/conilibrary_test_' + [guid]::NewGuid().ToString('N') + '.png'
    $local = Join-Path $script:ArtifactDir $Name
    $shot = Invoke-AdbShell "screencap -p $remote"
    if ($shot.ExitCode -ne 0) { throw ("screencap failed: " + ($shot.Output -replace '\r?\n', ' | ')) }
    $pull = Invoke-Adb -Arguments @('pull', $remote, $local)
    Invoke-AdbShell "rm -f $remote" | Out-Null
    if ($pull.ExitCode -ne 0 -or -not (Test-Path -LiteralPath $local -PathType Leaf)) {
        throw ("adb pull screenshot failed: " + ($pull.Output -replace '\r?\n', ' | '))
    }
    Add-Evidence $local | Out-Null
    return $local
}

function Invoke-ImageHelper {
    param([string[]]$Arguments)
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $raw = & $script:PythonExe '-W' 'ignore' $script:ImageHelper @Arguments 2>&1
        $exitCode = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prev
    }
    $text = (($raw | ForEach-Object { "$_" }) -join "`n").Trim()
    if ($exitCode -ne 0) { throw "image_analysis.py failed ($exitCode): $text" }
    try {
        return ($text | ConvertFrom-Json)
    } catch {
        throw "image_analysis.py returned invalid JSON: $text"
    }
}

function Get-ImageStats {
    param([Parameter(Mandatory = $true)][string]$Path)
    return Invoke-ImageHelper -Arguments @('stats', $Path)
}

function Compare-DeviceScreenshots {
    param(
        [Parameter(Mandatory = $true)][string]$Before,
        [Parameter(Mandatory = $true)][string]$After
    )
    return Invoke-ImageHelper -Arguments @('compare', $Before, $After)
}

function Invoke-DeviceTap {
    param([int]$X, [int]$Y)
    $res = Invoke-AdbShell "input tap $X $Y"
    if ($res.ExitCode -ne 0) { throw "input tap $X $Y failed: $($res.Output)" }
}

function Invoke-DeviceSwipe {
    param([int]$X1, [int]$Y1, [int]$X2, [int]$Y2, [int]$DurationMs = 400)
    $res = Invoke-AdbShell "input swipe $X1 $Y1 $X2 $Y2 $DurationMs"
    if ($res.ExitCode -ne 0) { throw "input swipe failed: $($res.Output)" }
}
