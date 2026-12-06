# Pure interval calculation shared by the Windows collector and its portable check.
function Get-CpuCorePercent {
    param([double]$CpuDeltaSeconds, [double]$IntervalSeconds)
    if ($IntervalSeconds -le 0) { return $null }
    # A literal integer 0 selects Math.Max(Int32, Int32) in PowerShell and rounds
    # fractional CPU seconds. Both arguments must remain floating point.
    return 100.0 * [Math]::Max(0.0, $CpuDeltaSeconds) / $IntervalSeconds
}
