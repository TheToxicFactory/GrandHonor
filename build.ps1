# PowerShell 7; both ZIP and Setup consume the same verified release payload.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'tools/release/common.ps1')
$context = Get-ReleaseContext
New-ReleasePayload $context
$null = Assert-Payload $context $context.Payload
$archive = Join-Path $context.Dist 'GrandHonor-win-x64.zip'
$entries = @(Get-ChildItem -LiteralPath $context.Payload | ForEach-Object FullName)
Compress-Archive -LiteralPath $entries -DestinationPath $archive -CompressionLevel Optimal -Force
Write-Host "Built $archive"
