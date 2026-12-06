# Full local release preparation. Requires the pinned cargo-audit from dependency-policy.json.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$context = Get-ReleaseContext
Invoke-Checked $context.Python @((Join-Path $PSScriptRoot 'audit.py'), '--output', (Join-Path $context.Obj 'audit'))
& (Join-Path $context.Root 'build.ps1')
& (Join-Path $context.Root 'installer/build.ps1') -PayloadDirectory $context.Payload
& (Join-Path $PSScriptRoot 'finalize.ps1')
