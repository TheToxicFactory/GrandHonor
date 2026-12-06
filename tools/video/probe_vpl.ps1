[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Executable,
    [Parameter(Mandatory = $true)][string]$OutputPath,
    [ValidateRange(10, 600)][int]$TimeoutSeconds = 180
)
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'The VPL process probe requires Windows PowerShell 7.' }
$executablePath = (Resolve-Path -LiteralPath $Executable).Path
$reportPath = [IO.Path]::GetFullPath($OutputPath)
$processReport = [IO.Path]::ChangeExtension($reportPath, '.process.json')
$null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($reportPath))
if ((Test-Path -LiteralPath $reportPath) -or (Test-Path -LiteralPath $processReport)) {
    throw 'Use a new report path; previous capability evidence is not overwritten.'
}
$report = [ordered]@{
    schema = 1; probe = 'GrandHonor VPL process launch'; unshipped = $true
    executable = $executablePath; executableSha256 = (Get-FileHash -LiteralPath $executablePath -Algorithm SHA256).Hash.ToLowerInvariant()
    startedUtc = [DateTime]::UtcNow.ToString('o'); platform = [Environment]::OSVersion.VersionString
    status = 'blocked'; processExitCode = $null; nativeReport = $reportPath
    inferenceTested = $false; fps = $null; runtimeModules = @()
}
$process = $null
try {
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $executablePath
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.ArgumentList.Add('--probe-vpl')
    $start.ArgumentList.Add($reportPath)
    $process = [Diagnostics.Process]::Start($start)
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (-not $process.WaitForExit(1000)) {
        if (-not $report.runtimeModules.Count) {
            try {
                $report.runtimeModules = @($process.Modules | Where-Object { $_.ModuleName -match '(?i)vpl|mfx' } | ForEach-Object {
                    [ordered]@{ name = $_.ModuleName; path = $_.FileName; fileVersion = $_.FileVersionInfo.FileVersion
                        sha256 = (Get-FileHash -LiteralPath $_.FileName -Algorithm SHA256).Hash.ToLowerInvariant() }
                })
            } catch { $report.moduleObservationError = $_.Exception.Message }
        }
        if ($clock.Elapsed.TotalSeconds -ge $TimeoutSeconds) {
            # Only the process created above belongs to this diagnostic operation.
            $process.Kill($true)
            $null = $process.WaitForExit(5000)
            throw "Probe exceeded $TimeoutSeconds seconds. Its own process was terminated."
        }
    }
    $report.processExitCode = $process.ExitCode
    $report.elapsedMilliseconds = $clock.Elapsed.TotalMilliseconds
    if (-not (Test-Path -LiteralPath $reportPath -PathType Leaf)) {
        throw "Probe exited $($process.ExitCode) without JSON. A missing/incompatible libvpl.dll can fail before main()."
    }
    $native = Get-Content -LiteralPath $reportPath -Raw | ConvertFrom-Json
    if ($native.schema -ne 1 -or $native.probe -ne 'GrandHonor VPL exact configuration' -or $native.inference_tested -ne $false) {
        throw 'Unexpected capability report schema or scope.'
    }
    $report.nativeReportSha256 = (Get-FileHash -LiteralPath $reportPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $report.status = if ($process.ExitCode -eq 0) { 'configuration_probe_completed' } else { 'blocked' }
    if ($process.ExitCode -ne 0) { $report.reason = "Native probe exit $($process.ExitCode); inspect per-configuration errors." }
} catch {
    $report.reason = $_.Exception.Message
} finally {
    if ($process) { $process.Dispose() }
    $bytes = [Text.UTF8Encoding]::new($false).GetBytes(($report | ConvertTo-Json -Depth 10) + "`n")
    $stream = [IO.File]::Open($processReport, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try { $stream.Write($bytes, 0, $bytes.Length) } finally { $stream.Dispose() }
}
Write-Output "$($report.status): $processReport"
if ($report.status -ne 'configuration_probe_completed') { exit 2 }
