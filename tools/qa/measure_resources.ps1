[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][int[]]$TargetProcessId,
    [Parameter(Mandatory = $true)][string]$Scenario,
    [ValidateRange(1, 3600)][int]$DurationSeconds = 60,
    [ValidateRange(100, 10000)][int]$IntervalMilliseconds = 1000,
    [string]$OutputDirectory = 'obj/qa/resources'
)
# Read-only sampling of explicitly selected processes. Does not launch GrandHonor,
# change power settings, prevent sleep, or claim to measure energy/GPU power.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'resource_math.ps1')
if (-not [System.Runtime.InteropServices.RuntimeInformation]::IsOSPlatform([System.Runtime.InteropServices.OSPlatform]::Windows)) {
    throw 'Resource measurements require Windows and the processes under test.'
}
$destination = [IO.Path]::GetFullPath($OutputDirectory)
New-Item -ItemType Directory -Force -Path $destination | Out-Null
$samples = [Collections.Generic.List[object]]::new()
$targets = @{}
foreach ($processNumber in ($TargetProcessId | Select-Object -Unique)) {
    $process = Get-Process -Id $processNumber -ErrorAction Stop
    $targets[$processNumber] = @{
        Name = $process.ProcessName
        Started = $process.StartTime.ToUniversalTime().ToString('o')
        Cpu = $process.TotalProcessorTime.TotalSeconds
        SampleAt = 0.0
        Ended = $false
    }
    $process.Dispose()
}
$clock = [Diagnostics.Stopwatch]::StartNew()
$logicalProcessors = [Environment]::ProcessorCount
$startUtc = [DateTime]::UtcNow.ToString('o')
do {
    foreach ($processNumber in $targets.Keys) {
        $target = $targets[$processNumber]
        if ($target.Ended) { continue }
        $process = Get-Process -Id $processNumber -ErrorAction SilentlyContinue
        try {
            $time = $clock.Elapsed.TotalSeconds
            if ($null -eq $process -or $process.StartTime.ToUniversalTime().ToString('o') -ne $target.Started) {
                $target.Ended = $true
                $samples.Add([pscustomobject]@{
                    Seconds = $time; ProcessId = $processNumber; Name = $target.Name; Status = 'exited'
                    CpuTotalSeconds = $null; CpuDeltaSeconds = $null; IntervalSeconds = $null
                    CpuMachinePercent = $null; CpuCorePercent = $null; WorkingSetBytes = $null
                    PrivateBytes = $null; Handles = $null; Threads = $null
                })
                continue
            }
            $cpu = $process.TotalProcessorTime.TotalSeconds
            $elapsed = $time - $target.SampleAt
            $cpuDelta = if ($target.SampleAt -gt 0) { [Math]::Max(0.0, $cpu - $target.Cpu) } else { $null }
            # The first sample has no measured interval; never report it as idle 0%.
            $corePercent = if ($target.SampleAt -gt 0 -and $elapsed -gt 0) {
                Get-CpuCorePercent -CpuDeltaSeconds $cpuDelta -IntervalSeconds $elapsed
            } else { $null }
            $samples.Add([pscustomobject]@{
                Seconds = [Math]::Round($time, 3); ProcessId = $processNumber; Name = $target.Name; Status = 'running'
                CpuTotalSeconds = $cpu; CpuDeltaSeconds = $cpuDelta
                IntervalSeconds = if ($target.SampleAt -gt 0) { $elapsed } else { $null }
                CpuMachinePercent = if ($null -ne $corePercent) { [Math]::Round($corePercent / $logicalProcessors, 4) } else { $null }
                CpuCorePercent = if ($null -ne $corePercent) { [Math]::Round($corePercent, 4) } else { $null }
                WorkingSetBytes = $process.WorkingSet64; PrivateBytes = $process.PrivateMemorySize64
                Handles = $process.HandleCount; Threads = $process.Threads.Count
            })
            $target.Cpu = $cpu
            $target.SampleAt = $time
        } finally { if ($null -ne $process) { $process.Dispose() } }
    }
    if ($clock.Elapsed.TotalSeconds -ge $DurationSeconds -or @($targets.Values | Where-Object { -not $_.Ended }).Count -eq 0) { break }
    Start-Sleep -Milliseconds $IntervalMilliseconds
} while ($true)
$clock.Stop()
$samples | Export-Csv -LiteralPath (Join-Path $destination 'samples.csv') -NoTypeInformation -Encoding utf8
$aggregates = foreach ($processNumber in $targets.Keys) {
    $rows = @($samples | Where-Object { $_.ProcessId -eq $processNumber -and $_.Status -eq 'running' })
    $validCpu = @($rows | Where-Object { $null -ne $_.CpuMachinePercent })
    [pscustomobject]@{
        ProcessId = $processNumber; Name = $targets[$processNumber].Name; StartUtc = $targets[$processNumber].Started
        Samples = $rows.Count; ObservedExit = $targets[$processNumber].Ended
        MeanMachineCpuPercent = if ($validCpu.Count) {
            (Get-CpuCorePercent -CpuDeltaSeconds ($validCpu | Measure-Object CpuDeltaSeconds -Sum).Sum -IntervalSeconds ($validCpu | Measure-Object IntervalSeconds -Sum).Sum) / $logicalProcessors
        } else { $null }
        MaxWorkingSetBytes = ($rows | Measure-Object WorkingSetBytes -Maximum).Maximum
        MaxPrivateBytes = ($rows | Measure-Object PrivateBytes -Maximum).Maximum
        HandleDelta = if ($rows.Count -gt 1) { $rows[-1].Handles - $rows[0].Handles } else { $null }
        ThreadDelta = if ($rows.Count -gt 1) { $rows[-1].Threads - $rows[0].Threads } else { $null }
    }
}
[ordered]@{
    schemaVersion = 2; scenario = $Scenario; startUtc = $startUtc; durationSeconds = $clock.Elapsed.TotalSeconds
    os = [Environment]::OSVersion.VersionString; logicalProcessors = $logicalProcessors
    powerShellVersion = $PSVersionTable.PSVersion.ToString()
    scope = 'Process CPU/memory/handle/thread samples only; no energy, GPU or Modern Standby measurement'
    cpuDefinition = 'Core percent: fractional delta CPU seconds / wall seconds * 100. Machine percent: core percent / logical processors. Summary is weighted by measured interval duration.'
    processes = @($aggregates)
} | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $destination 'summary.json') -Encoding utf8
Write-Output "Saved resource samples to $destination"
