param([string]$OutputDirectory = '', [string]$PayloadDirectory = '')
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '../tools/release/common.ps1')
$context = Get-ReleaseContext

if ($PayloadDirectory) {
    $payload = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($PayloadDirectory)
} else {
    New-ReleasePayload $context
    $payload = $context.Payload
}
$null = Assert-Payload $context $payload

# Prefer Inno Setup 7 even when an older ISCC is on PATH.
$iscc = @(Join-Path $env:ProgramFiles 'Inno Setup 7/ISCC.exe'
    Join-Path $env:LOCALAPPDATA 'Programs/Inno Setup 7/ISCC.exe') |
    Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (!$iscc) {
    $compiler = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($compiler -and (Split-Path -Parent $compiler.Source) -match 'Inno Setup 7') { $iscc = $compiler.Source }
}
if (!$iscc) { throw 'Inno Setup 7 is required.' }

$output = if ($OutputDirectory) { $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory) } else { $context.Dist }
$null = New-Item -ItemType Directory -Path $output -Force
$hostHash = (Get-FileHash -LiteralPath (Join-Path $payload 'GrandHonor.exe') -Algorithm SHA256).Hash
$panelHash = (Get-FileHash -LiteralPath (Join-Path $payload 'GrandHonor.Panel.exe') -Algorithm SHA256).Hash
$branding = Join-Path $context.Root 'obj/installer-branding'
& (Join-Path $PSScriptRoot 'theme.ps1') -OutputDirectory $branding
Invoke-Checked $iscc @("/O$output", "/DAppVersion=$($context.Version)", "/DPayloadDir=$payload", "/DHostHash=$hostHash", "/DPanelHash=$panelHash", "/DBrandDir=$branding", (Join-Path $PSScriptRoot 'GrandHonor.iss'))
$setup = Join-Path $output 'GrandHonor-Setup-x64.exe'
Sign-ReleaseFile $setup
Write-Host "Built $setup from the verified payload."
