$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$context = Get-ReleaseContext
$null = Assert-Payload $context $context.Payload
Invoke-Checked $context.Python @((Join-Path $PSScriptRoot 'finalize.py'), '--root', $context.Root, '--dist', $context.Dist)
