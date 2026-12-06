[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$PanelPath,
    [string]$OutputDirectory = 'obj/qa/panel',
    [ValidateRange(5, 120)][int]$TimeoutSeconds = 35,
    [ValidateRange(1, 120)][int]$ResourceSampleSeconds = 15,
    [ValidateRange(0, 60)][int]$WarmupSeconds = 2,
    [string[]]$Tabs = @('battery', 'display', 'keyboard', 'touchpad', 'drivers', 'settings')
)
# Real GPUI window, synthetic provider only. Never starts the elevated host or touches hardware.
# Exit 0 = all requested windows captured and closed normally; 1 = failure; 2 = GUI unavailable.
$ErrorActionPreference = 'Stop'
$panelFile = (Resolve-Path -LiteralPath $PanelPath).Path
$outputPath = [System.IO.Path]::GetFullPath($OutputDirectory)
New-Item -ItemType Directory -Force -Path $outputPath | Out-Null
$resultPath = Join-Path $outputPath 'result.json'
$results = [System.Collections.Generic.List[object]]::new()
$overall = 'passed'
$summary = [ordered]@{
    schemaVersion = 1
    fixture = $true
    panel = $panelFile
    panelSha256 = (Get-FileHash -LiteralPath $panelFile -Algorithm SHA256).Hash.ToLowerInvariant()
    warmupSeconds = $WarmupSeconds
    resourceSampleSeconds = $ResourceSampleSeconds
    scope = 'Real GPUI process/window with synthetic data; no host, firmware, Win11-specific or Narrator verification'
    reviewRequired = 'Screenshots require human visual review; color sampling only rejects blank frames'
    os = [System.Environment]::OSVersion.VersionString
    status = 'running'
    cases = @()
}
function Save-Summary {
    $summary.status = $script:overall
    $summary.cases = @($script:results.ToArray())
    $summary | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $resultPath -Encoding utf8
}
try {
    if (-not [System.Runtime.InteropServices.RuntimeInformation]::IsOSPlatform([System.Runtime.InteropServices.OSPlatform]::Windows)) {
        $overall = 'blocked'
        throw 'A real Windows desktop is required for the GPUI smoke run.'
    }
    $python = (Get-Command python -ErrorAction Stop).Source
    $fixture = Join-Path $PSScriptRoot 'panel_fixture.py'
    Add-Type -AssemblyName System.Drawing
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class GrandHonorPanelSmoke {
    public delegate bool EnumProc(IntPtr hwnd, IntPtr param);
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] private static extern bool EnumWindows(EnumProc callback, IntPtr param);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out Rect rect);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hwnd, uint message, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr context);
    public static IntPtr FindVisible(uint targetPid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((hwnd, param) => {
            uint pid; GetWindowThreadProcessId(hwnd, out pid);
            Rect r;
            if (pid == targetPid && IsWindowVisible(hwnd) && GetWindowRect(hwnd, out r) && r.Right > r.Left && r.Bottom > r.Top) {
                found = hwnd; return false;
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }
}
'@
    [GrandHonorPanelSmoke]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null

    function Test-CaptureContent($Bitmap) {
        $colors = [System.Collections.Generic.HashSet[int]]::new()
        for ($yi = 1; $yi -le 24; $yi++) {
            for ($xi = 1; $xi -le 24; $xi++) {
                $x = [Math]::Min($Bitmap.Width - 1, [int]($Bitmap.Width * $xi / 25))
                $y = [Math]::Min($Bitmap.Height - 1, [int]($Bitmap.Height * $yi / 25))
                [void]$colors.Add($Bitmap.GetPixel($x, $y).ToArgb())
            }
        }
        return $colors.Count
    }

    foreach ($tab in $Tabs) {
        if ($tab -notin @('battery', 'display', 'keyboard', 'touchpad', 'drivers', 'settings')) { throw "Unknown fixture tab: $tab" }
        $case = [ordered]@{ tab = $tab; status = 'running'; fixture = $true; panelPid = $null; requests = 0; externalChange = $false; capture = $null; resources = $null; close = 'not-started'; error = $null }
        $fixtureProcess = $null
        $panelProcess = $null
        $panelHwnd = [IntPtr]::Zero
        $statusFile = Join-Path $outputPath "$tab-status.json"
        $traceFile = Join-Path $outputPath "$tab-fixture.log"
        $capturePath = Join-Path $outputPath "fixture-$tab.png"
        Remove-Item -LiteralPath $statusFile -ErrorAction SilentlyContinue
        try {
            # ProcessStartInfo.ArgumentList preserves paths and spaces without shell interpolation.
            $start = [System.Diagnostics.ProcessStartInfo]::new()
            $start.FileName = $python
            $start.UseShellExecute = $false
            $start.CreateNoWindow = $true
            foreach ($argument in @($fixture, '--panel', $panelFile, '--tab', $tab, '--status', $statusFile, '--log', $traceFile, '--external-after', '2')) {
                [void]$start.ArgumentList.Add($argument)
            }
            $fixtureProcess = [System.Diagnostics.Process]::Start($start)
            $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
            $health = $null
            do {
                if (Test-Path -LiteralPath $statusFile) {
                    $health = Get-Content -Raw -LiteralPath $statusFile | ConvertFrom-Json
                    $case.panelPid = $health.panelPid
                    $case.requests = $health.requests
                    $case.externalChange = $health.externalChange
                    $panelProcess = Get-Process -Id $health.panelPid -ErrorAction SilentlyContinue
                    $panelHwnd = [GrandHonorPanelSmoke]::FindVisible([uint32]$health.panelPid)
                    if ($health.phase -eq 'exited') { throw "Panel exited before capture (exit $($health.exitCode)); see $traceFile" }
                    if ($panelHwnd -ne [IntPtr]::Zero -and $health.requests -ge 2 -and $health.externalChange) { break }
                }
                if ($fixtureProcess.HasExited) { throw "Fixture exited before a responsive window (exit $($fixtureProcess.ExitCode)); see $traceFile" }
                Start-Sleep -Milliseconds 200
            } while ([DateTime]::UtcNow -lt $deadline)
            if ($panelHwnd -eq [IntPtr]::Zero -or $null -eq $health -or -not $health.externalChange) {
                $case.status = 'blocked'
                throw 'No responsive visible GPUI window in the current desktop session before the timeout.'
            }
            # Only the owned synthetic window is brought forward; the capture is cropped to it.
            [GrandHonorPanelSmoke]::SetWindowPos($panelHwnd, [IntPtr](-1), 0, 0, 0, 0, 0x43) | Out-Null
            [GrandHonorPanelSmoke]::SetForegroundWindow($panelHwnd) | Out-Null
            Start-Sleep -Milliseconds 800
            if ($WarmupSeconds -gt 0) { Start-Sleep -Seconds $WarmupSeconds }
            # Read-only samples of this exact real panel process. The fixture and a
            # virtual runner do not establish host cost, laptop energy or leak freedom.
            $resourcePath = Join-Path $outputPath "resources-$tab"
            & (Join-Path $PSScriptRoot 'measure_resources.ps1') -TargetProcessId $health.panelPid -Scenario "synthetic-panel-open-$tab" -DurationSeconds $ResourceSampleSeconds -OutputDirectory $resourcePath | Out-Host
            $resourceSummary = Get-Content -Raw -LiteralPath (Join-Path $resourcePath 'summary.json') | ConvertFrom-Json
            if ($resourceSummary.processes.Count -ne 1 -or $resourceSummary.processes[0].ObservedExit) { throw 'The panel exited during its resource sample.' }
            $case.resources = [ordered]@{ summary = (Join-Path $resourcePath 'summary.json'); samples = (Join-Path $resourcePath 'samples.csv'); durationSeconds = $resourceSummary.durationSeconds }
            $bounds = [GrandHonorPanelSmoke+Rect]::new()
            if (-not [GrandHonorPanelSmoke]::GetWindowRect($panelHwnd, [ref]$bounds)) { throw 'Could not read the panel bounds.' }
            $width = $bounds.Right - $bounds.Left
            $height = $bounds.Bottom - $bounds.Top
            if ($width -le 0 -or $height -le 0 -or $width -gt 8192 -or $height -gt 8192) { throw 'Invalid capture dimensions.' }
            $bitmap = [System.Drawing.Bitmap]::new($width, $height)
            $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
            try {
                $dc = $graphics.GetHdc()
                try { $printed = [GrandHonorPanelSmoke]::PrintWindow($panelHwnd, $dc, 2) }
                finally { $graphics.ReleaseHdc($dc) }
                $method = 'PrintWindow'
                $colorCount = Test-CaptureContent $bitmap
                if (-not $printed -or $colorCount -lt 12) {
                    $graphics.CopyFromScreen($bounds.Left, $bounds.Top, 0, 0, $bitmap.Size)
                    $method = 'CopyFromScreen'
                    $colorCount = Test-CaptureContent $bitmap
                }
                $bitmap.Save($capturePath, [System.Drawing.Imaging.ImageFormat]::Png)
                $case.capture = [ordered]@{ path = $capturePath; method = $method; width = $width; height = $height; sampledColors = $colorCount }
                if ($colorCount -lt 12) {
                    $case.status = 'blocked'
                    throw 'Capture is blank or uniform; GPU/desktop rendering could not be verified. The PNG is retained as evidence.'
                }
            } finally { $graphics.Dispose(); $bitmap.Dispose() }
            $case.status = 'passed'
        } catch {
            if ($case.status -ne 'blocked') { $case.status = 'failed' }
            $case.error = $_.Exception.Message
        } finally {
            if ($panelHwnd -ne [IntPtr]::Zero) {
                [GrandHonorPanelSmoke]::PostMessageW($panelHwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
            }
            if ($null -ne $panelProcess) {
                if ($panelProcess.WaitForExit(5000)) { $case.close = 'normal'; $case.panelExitCode = $panelProcess.ExitCode }
                else {
                    $case.close = 'forced-after-timeout'
                    $panelProcess.Kill()
                    if ($case.status -eq 'passed') { $case.status = 'failed'; $case.error = 'The window did not close normally after WM_CLOSE.' }
                }
                $panelProcess.Dispose()
            }
            if ($null -ne $fixtureProcess) {
                if (-not $fixtureProcess.WaitForExit(5000)) {
                    $fixtureProcess.Kill($true)
                    if ($case.status -eq 'passed') { $case.status = 'failed'; $case.error = 'The fixture did not finish after panel close.' }
                } elseif ($case.status -eq 'passed') {
                    # Get-Process may not retain an exit code. The provider owns the
                    # child process handle and records its actual exit code atomically.
                    $finalHealth = Get-Content -Raw -LiteralPath $statusFile | ConvertFrom-Json
                    $case.panelExitCode = $finalHealth.exitCode
                    if ($fixtureProcess.ExitCode -ne 0 -or $finalHealth.phase -ne 'exited' -or $finalHealth.panelPid -ne $case.panelPid -or $finalHealth.exitCode -ne 0) {
                        $case.status = 'failed'; $case.error = 'The panel or its fixture did not exit successfully.'
                    }
                }
                $fixtureProcess.Dispose()
            }
            $results.Add([pscustomobject]$case)
            if ($case.status -eq 'failed') { $overall = 'failed' }
            elseif ($case.status -eq 'blocked' -and $overall -eq 'passed') { $overall = 'blocked' }
            Save-Summary
        }
    }
    if ($overall -eq 'passed') {
        $interaction = & (Join-Path $PSScriptRoot 'panel_interactions.ps1') -PanelPath $panelFile -OutputDirectory $outputPath -TimeoutSeconds $TimeoutSeconds
        $results.Add($interaction)
        if ($interaction.status -ne 'passed') { $overall = 'failed' }
        Save-Summary
    }
} catch {
    if ($overall -ne 'blocked') { $overall = 'failed' }
    $summary.error = $_.Exception.Message
} finally { Save-Summary }
Write-Output "Panel fixture smoke: $overall ($resultPath)"
if ($overall -eq 'passed') { exit 0 }
if ($overall -eq 'blocked') { exit 2 }
exit 1
