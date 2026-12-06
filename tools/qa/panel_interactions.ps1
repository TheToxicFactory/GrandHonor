[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$PanelPath,
    [Parameter(Mandatory = $true)][string]$OutputDirectory,
    [ValidateRange(5, 120)][int]$TimeoutSeconds = 35
)
# Called by panel_smoke after its uninstrumented resource samples. Bounds come from the
# actual GPUI layout; mouse/activation messages go through the native window event loop.
# Provider actions remain synthetic, so this is not evidence of HDR or tray hardware.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'read_atomic_json.ps1')
$folder = Join-Path $OutputDirectory 'interactions'
New-Item -ItemType Directory -Force -Path $folder | Out-Null
$statusFile = Join-Path $folder 'status.json'
$layoutFile = Join-Path $folder 'layout.json'
$result = [ordered]@{ name = 'native-control-interactions'; fixture = $true; status = 'running'; panelPid = $null; checks = @(); error = $null }
$checks = [System.Collections.Generic.List[string]]::new()
$provider = $null
$panel = $null
$hwnd = [IntPtr]::Zero

function Read-Json([string]$Path) {
    try { if (Test-Path -LiteralPath $Path) { return Read-AtomicJson -Path $Path } } catch { }
    return $null
}
function Wait-Condition([scriptblock]$Condition, [string]$Description, [int]$Seconds = 12) {
    $deadline = [DateTime]::UtcNow.AddSeconds($Seconds)
    do {
        $value = & $Condition
        if ($value) { return $value }
        if ($null -ne $panel -and $panel.HasExited) { throw "Panel exited while waiting for $Description." }
        Start-Sleep -Milliseconds 40
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Timed out waiting for $Description."
}
function Get-Control([string]$Id) {
    Wait-Condition {
        $frame = Read-Json $layoutFile
        if ($null -ne $frame -and -not $frame.busy) {
            $matches = @($frame.controls | Where-Object id -CEQ $Id)
            if ($matches.Count -eq 1) { return $matches[0] }
        }
    } "rendered control $Id"
}
function Send-Mouse([uint32]$Message, [int]$X, [int]$Y, [int]$Buttons = 0) {
    $position = [IntPtr](($Y -shl 16) -bor ($X -band 65535))
    if (-not [GrandHonorPanelSmoke]::PostMessageW($hwnd, $Message, [IntPtr]$Buttons, $position)) { throw 'Mouse event delivery failed.' }
}
function Click-Control([string]$Id) {
    $control = Get-Control $Id
    $x = [int][Math]::Round(($control.x + $control.width / 2.0) * $control.scale)
    $y = [int][Math]::Round(($control.y + $control.height / 2.0) * $control.scale)
    Send-Mouse 0x0200 $x $y
    Send-Mouse 0x0201 $x $y 1
    Start-Sleep -Milliseconds 20
    Send-Mouse 0x0202 $x $y
}
function Wait-Page([string]$Key) {
    Wait-Condition {
        $frame = Read-Json $layoutFile
        if ($null -ne $frame -and $frame.path[-1] -ceq $Key -and -not $frame.busy) { return $frame }
    } "page $Key" | Out-Null
    Start-Sleep -Milliseconds 350 # finite page transition, before sampling geometry
}
try {
    Remove-Item -LiteralPath $statusFile, $layoutFile -ErrorAction SilentlyContinue
    $start = [System.Diagnostics.ProcessStartInfo]::new()
    $start.FileName = (Get-Command python -ErrorAction Stop).Source
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    foreach ($argument in @((Join-Path $PSScriptRoot 'panel_fixture.py'), '--panel', $PanelPath,
        '--status', $statusFile, '--log', (Join-Path $folder 'fixture.log'), '--layout', $layoutFile,
        '--allow-dismiss', '--response-delay-ms', '40')) { [void]$start.ArgumentList.Add($argument) }
    $provider = [System.Diagnostics.Process]::Start($start)
    $health = Wait-Condition {
        $health = Read-Json $statusFile
        if ($null -ne $health -and $health.requests -ge 1) { return $health }
    } 'fixture startup' $TimeoutSeconds
    $result.panelPid = $health.panelPid
    $panel = Get-Process -Id $health.panelPid -ErrorAction Stop
    $hwnd = Wait-Condition {
        $found = [GrandHonorPanelSmoke]::FindVisible($health.panelPid)
        if ($found -ne [IntPtr]::Zero) { return $found }
    } 'visible native panel' $TimeoutSeconds
    [GrandHonorPanelSmoke]::SetForegroundWindow($hwnd) | Out-Null
    [GrandHonorPanelSmoke]::PostMessageW($hwnd, 0x0006, [IntPtr]1, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Milliseconds 600
    $beforeDismiss = (Read-Json $layoutFile).serial
    Click-Control 'dismiss-notice'
    Wait-Condition {
        $frame = Read-Json $layoutFile
        if ($null -ne $frame -and -not $frame.busy -and $frame.serial -gt $beforeDismiss -and @($frame.controls | Where-Object id -CEQ 'dismiss-notice').Count -eq 0) { return $true }
    } 'layout after dismissing the notice' | Out-Null

    foreach ($metric in @('cpu_load', 'gpu_load', 'ram_load')) {
        Click-Control "pin:$metric"
        Wait-Condition { $health = Read-Json $statusFile; if ($health.state."pin_$metric") { return $true } } "tray selection $metric" | Out-Null
        $checks.Add("native pin click -> synthetic $metric selection")
    }
    Click-Control 'item:fixture:page/Профиль производительности'
    Wait-Page 'fixture:page/Профиль производительности'
    Click-Control 'item:fixture:mode/0'
    Wait-Condition { $health = Read-Json $statusFile; if ($health.state.mode -eq 0) { return $true } } 'profile selection' | Out-Null
    Click-Control 'item:fixture:page/Результат и восстановление'
    Wait-Page 'fixture:page/Результат и восстановление'
    Click-Control 'item:fixture:page/Параметры процессора'
    Wait-Page 'fixture:page/Параметры процессора'
    Click-Control 'crumb-1'
    Wait-Page 'fixture:page/Профиль производительности'
    $checks.Add('native profile selection, result/processor pages and breadcrumb navigation')

    Click-Control 'tab:fixture:page/Экран'
    Wait-Page 'fixture:page/Экран'
    Click-Control 'item:fixture:page/HDR'
    Wait-Page 'fixture:page/HDR'
    $track = Get-Control 'slider:fixture:slider/sdr_white'
    $y = [int][Math]::Round(($track.y + $track.height / 2.0) * $track.scale)
    $left = [int][Math]::Round($track.x * $track.scale)
    $width = [int][Math]::Round($track.width * $track.scale)
    $x = $left + [int]($width * 0.1)
    $drag = [System.Diagnostics.Stopwatch]::StartNew()
    Send-Mouse 0x0200 $x $y
    Send-Mouse 0x0201 $x $y 1
    for ($index = 1; $index -le 60; $index++) {
        $x = [Math]::Min($left + $width - 1, $left + [int]($width * (0.1 + 0.9 * $index / 60.0)))
        Send-Mouse 0x0200 $x $y 1
        Start-Sleep -Milliseconds 8
    }
    Send-Mouse 0x0202 $x $y
    $drag.Stop()
    # A display write can deliver an activation bounce immediately after release.
    [GrandHonorPanelSmoke]::PostMessageW($hwnd, 0x0006, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    $health = Wait-Condition {
        $health = Read-Json $statusFile
        if (@($health.sliderEvents | Where-Object phase -EQ 'commit').Count -ge 1) { return $health }
    } 'final SDR commit'
    Start-Sleep -Milliseconds 300
    if ([GrandHonorPanelSmoke]::FindVisible($health.panelPid) -eq [IntPtr]::Zero) { throw 'Panel hid after slider release / activation bounce.' }
    $previews = @($health.sliderEvents | Where-Object phase -EQ 'preview')
    $commits = @($health.sliderEvents | Where-Object phase -EQ 'commit')
    $upperBound = [Math]::Ceiling($drag.Elapsed.TotalMilliseconds / 50.0) + 2
    if ($previews.Count -lt 2 -or $previews.Count -gt $upperBound) { throw "Live previews were missing or unbounded: $($previews.Count), bound $upperBound." }
    if ($commits.Count -ne 1 -or $commits[0].value -ne 480 -or $health.sliderEvents[-1].phase -ne 'commit') { throw 'The gesture did not finish with exactly one final 480-nit commit.' }
    $result.slider = [ordered]@{ previews = $previews.Count; commits = $commits.Count; finalValue = $health.state.sdr_white; dragMs = $drag.Elapsed.TotalMilliseconds; maximumPreviews = $upperBound }
    $checks.Add('native SDR drag -> bounded previews + one final commit; visible after release/activation bounce')

    # Outside the short display guard, an inactive unpinned panel must hide and stop polling.
    [GrandHonorPanelSmoke]::PostMessageW($hwnd, 0x0006, [IntPtr]1, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Milliseconds 1200
    [GrandHonorPanelSmoke]::PostMessageW($hwnd, 0x0006, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    Wait-Condition { [GrandHonorPanelSmoke]::FindVisible($health.panelPid) -eq [IntPtr]::Zero } 'ordinary focus dismissal' | Out-Null
    Start-Sleep -Milliseconds 200 # allow an already in-flight reply to settle
    $before = (Read-Json $statusFile).requests
    Start-Sleep -Milliseconds 1400
    $after = (Read-Json $statusFile).requests
    if ($after -ne $before) { throw "Hidden panel continued polling: $before -> $after." }
    if (-not $panel.WaitForExit(18000)) { throw 'The hidden panel did not exit after its 15-second warm interval.' }
    if (-not $provider.WaitForExit(5000)) { throw 'Provider did not finish after hidden panel exit.' }
    $final = Read-Json $statusFile
    if ($final.phase -ne 'exited' -or $final.exitCode -ne 0 -or $provider.ExitCode -ne 0) { throw 'Hidden process/provider exited unsuccessfully.' }
    $checks.Add('normal unpinned dismissal, no hidden polling, warm process exits normally')
    $result.status = 'passed'
} catch {
    $result.status = 'failed'
    $result.error = $_.Exception.Message
} finally {
    if ($null -ne $panel -and -not $panel.HasExited) {
        if ($hwnd -ne [IntPtr]::Zero) { [GrandHonorPanelSmoke]::PostMessageW($hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null }
        if (-not $panel.WaitForExit(5000)) { $panel.Kill() }
    }
    if ($null -ne $provider -and -not $provider.HasExited -and -not $provider.WaitForExit(5000)) { $provider.Kill($true) }
    if ($null -ne $panel) { $panel.Dispose() }
    if ($null -ne $provider) { $provider.Dispose() }
    $result.checks = @($checks.ToArray())
    $result | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $folder 'result.json') -Encoding utf8
}
[pscustomobject]$result
