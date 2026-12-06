[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$HostPath,
    [string]$OutputDirectory = 'obj/qa/host',
    [ValidateRange(1, 120)][int]$SampleSeconds = 15,
    [ValidateRange(0, 60)][int]$WarmupSeconds = 10,
    [switch]$DisposableEnvironment
)
# Starts the actual resident host. Run only on a disposable elevated Windows VM.
# No profile is configured; vendor hardware writes may still be attempted at startup.
# This is a VM lifecycle/resource check, not a HONOR energy or sensor calibration test.
$ErrorActionPreference = 'Stop'
if (-not [Runtime.InteropServices.RuntimeInformation]::IsOSPlatform([Runtime.InteropServices.OSPlatform]::Windows)) {
    throw 'The resident-host smoke requires Windows.'
}
if (-not $DisposableEnvironment -and $env:GITHUB_ACTIONS -ne 'true') {
    throw 'Use an isolated Windows VM and pass -DisposableEnvironment. This script starts the resident hardware host.'
}
$principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) { throw 'An elevated disposable Windows session is required.' }
$hostFile = (Resolve-Path -LiteralPath $HostPath).Path
$outputPath = [IO.Path]::GetFullPath($OutputDirectory)
New-Item -ItemType Directory -Force -Path $outputPath | Out-Null
$settingsFile = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'GrandHonor/settings.json'
$backupFile = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'GrandHonor/settings-backup.json'
$installedRoot = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'GrandHonor'
if ((Test-Path -LiteralPath $settingsFile) -or (Test-Path -LiteralPath $backupFile) -or (Test-Path -LiteralPath $installedRoot) -or
    @(Get-Process -Name 'GrandHonor', 'GrandHonor.Panel' -ErrorAction SilentlyContinue).Count -gt 0) {
    throw 'Existing GrandHonor settings, backup, installation or processes found. Refusing to modify that session.'
}
Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class GrandHonorHostSmoke {
    public delegate bool EnumProc(IntPtr hwnd, IntPtr param);
    [DllImport("user32.dll")] private static extern bool EnumWindows(EnumProc callback, IntPtr param);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetClassNameW(IntPtr hwnd, StringBuilder name, int count);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hwnd, uint message, IntPtr wp, IntPtr lp);
    public static IntPtr Find(uint targetPid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((hwnd, param) => {
            uint pid; GetWindowThreadProcessId(hwnd, out pid);
            if (pid != targetPid) return true;
            var name = new StringBuilder(128);
            GetClassNameW(hwnd, name, name.Capacity);
            if (name.ToString() == "GrandHonorHostWindow") { found = hwnd; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
}
'@
$cases = [Collections.Generic.List[object]]::new()
$report = [ordered]@{
    schemaVersion = 1; status = 'running'
    hostSha256 = (Get-FileHash -LiteralPath $hostFile -Algorithm SHA256).Hash.ToLowerInvariant()
    os = [Environment]::OSVersion.VersionString
    logicalProcessors = [Environment]::ProcessorCount
    sampleSeconds = $SampleSeconds; warmupSeconds = $WarmupSeconds
    scope = 'Real background host on a disposable Windows VM, fresh preferences, no selected power profile; normal quit and process resources with zero/all six tray metrics. No physical HONOR, GPU energy, temperature calibration, Explorer visual acceptance or long-term leak claim.'
    cases = @(); error = $null
}
$process = $null
$settingsOwned = $false
try {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $settingsFile) | Out-Null
    foreach ($mask in @(0, 63)) {
        $scenario = if ($mask -eq 0) { 'resident-no-metrics' } else { 'resident-six-metrics' }
        $fixture = @{ format = 'GrandHonor settings'; settings = @{ Language = 'en'; QaSentinel = 'host-owned-fixture'; AutomaticUpdateChecks = 0; NotificationsEnabled = 0; TrayMetrics = $mask } }
        [IO.File]::WriteAllText($settingsFile, ($fixture | ConvertTo-Json -Depth 6), [Text.UTF8Encoding]::new($false))
        $settingsOwned = $true
        $start = [Diagnostics.ProcessStartInfo]::new()
        $start.FileName = $hostFile
        $start.WorkingDirectory = $outputPath
        $start.UseShellExecute = $false
        [void]$start.ArgumentList.Add('--background')
        $process = [Diagnostics.Process]::Start($start)
        $window = [IntPtr]::Zero
        $deadline = [DateTime]::UtcNow.AddSeconds(25)
        do {
            if ($process.HasExited) { throw "Host exited before creating its message window (exit $($process.ExitCode))." }
            $window = [GrandHonorHostSmoke]::Find([uint32]$process.Id)
            if ($window -ne [IntPtr]::Zero) { break }
            Start-Sleep -Milliseconds 100
        } while ([DateTime]::UtcNow -lt $deadline)
        if ($window -eq [IntPtr]::Zero) { throw 'Host message window did not appear before the timeout.' }
        if ($WarmupSeconds -gt 0) { Start-Sleep -Seconds $WarmupSeconds }
        $resourcePath = Join-Path $outputPath $scenario
        & (Join-Path $PSScriptRoot 'measure_resources.ps1') -TargetProcessId $process.Id -Scenario $scenario -DurationSeconds $SampleSeconds -OutputDirectory $resourcePath | Out-Host
        $resources = Get-Content -Raw -LiteralPath (Join-Path $resourcePath 'summary.json') | ConvertFrom-Json
        if ($resources.processes.Count -ne 1 -or $resources.processes[0].ObservedExit) { throw 'Host exited during the resource sample.' }
        $quitClock = [Diagnostics.Stopwatch]::StartNew()
        if (-not [GrandHonorHostSmoke]::PostMessageW($window, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)) { throw 'Could not send WM_CLOSE to the owned host window.' }
        if (-not $process.WaitForExit(15000)) { throw 'Host did not exit after WM_CLOSE. The owned process is left for VM teardown.' }
        $quitClock.Stop()
        if ($process.ExitCode -ne 0) { throw "Host quit failed (exit $($process.ExitCode))." }
        $settings = Get-Content -Raw -LiteralPath $settingsFile | ConvertFrom-Json
        if ($settings.settings.QaSentinel -ne 'host-owned-fixture') { throw 'The host lost its preference sentinel.' }
        $cases.Add([pscustomobject]@{
            id = $scenario; status = 'passed'; trayMask = $mask; processId = $process.Id
            exitCode = $process.ExitCode; quitMilliseconds = $quitClock.ElapsedMilliseconds
            resources = (Join-Path $resourcePath 'summary.json')
        })
        $process.Dispose(); $process = $null
    }
    $report.status = 'passed'
} catch {
    $report.status = 'failed'
    $report.error = $_.Exception.Message
} finally {
    $running = $null -ne $process -and -not $process.HasExited
    if ($running) {
        $window = [GrandHonorHostSmoke]::Find([uint32]$process.Id)
        if ($window -ne [IntPtr]::Zero) { [void][GrandHonorHostSmoke]::PostMessageW($window, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) }
        $running = -not $process.WaitForExit(15000)
    }
    if ($running) { $report.cleanupDeferredForProcess = $process.Id }
    if ($null -ne $process) { $process.Dispose() }
    # Neither file existed at entry. Preserve files if a live host still owns them.
    if ($settingsOwned -and -not $running) {
        foreach ($file in @($settingsFile, $backupFile)) { Remove-Item -LiteralPath $file -ErrorAction SilentlyContinue }
    }
    $report.cases = @($cases.ToArray())
    $report | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $outputPath 'result.json') -Encoding utf8
}
Write-Output "Resident-host smoke: $($report.status) ($(Join-Path $outputPath 'result.json'))"
if ($report.status -ne 'passed') { exit 1 }
