$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'resource_math.ps1')
foreach ($case in @(
    @{ Delta = 0.001; Interval = 1.0; Expected = 0.1 },
    @{ Delta = 0.12; Interval = 1.0; Expected = 12.0 },
    @{ Delta = 0.51; Interval = 1.0; Expected = 51.0 },
    @{ Delta = 1.51; Interval = 1.0; Expected = 151.0 },
    @{ Delta = 0.125; Interval = 0.25; Expected = 50.0 },
    @{ Delta = -0.5; Interval = 1.0; Expected = 0.0 }
)) {
    $actual = Get-CpuCorePercent -CpuDeltaSeconds $case.Delta -IntervalSeconds $case.Interval
    if ([Math]::Abs($actual - $case.Expected) -gt 0.000001) {
        throw "CPU interval calculation failed: $($case.Delta) seconds / $($case.Interval) seconds gave $actual, expected $($case.Expected)."
    }
}
if ($null -ne (Get-CpuCorePercent -CpuDeltaSeconds 0.5 -IntervalSeconds 0.0)) {
    throw 'A missing elapsed interval must not be reported as measured idle CPU.'
}
Write-Output 'CPU interval regressions passed, including fractional and multicore CPU time.'
