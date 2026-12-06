# Tests payload validation and native exit handling with harmless temporary files only.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$temporary = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString())
try {
    Reset-OwnedDirectory $temporary
    $caller = (Get-Location).Path
    $directoryContext = [pscustomobject]@{ Root = $temporary }
    $observed = Invoke-AtReleaseRoot $directoryContext { (Get-Location).Path }
    if ($observed -ne $temporary -or (Get-Location).Path -ne $caller) { throw 'Release root or caller location was incorrect after success.' }
    $rejected = $false
    try {
        Invoke-AtReleaseRoot $directoryContext {
            if ((Get-Location).Path -ne $temporary) { throw 'Release root was not selected.' }
            throw 'Deliberate scoped-directory failure.'
        }
    } catch { $rejected = $_.Exception.Message -eq 'Deliberate scoped-directory failure.' }
    if (!$rejected -or (Get-Location).Path -ne $caller) { throw 'The caller location was not restored after release failure.' }
    $context = [pscustomobject]@{ Version = '1.2.3'; Target = 'x86_64-pc-windows-msvc'; Commit = 'fixture' }
    $payload = Join-Path $temporary 'payload'
    Reset-OwnedDirectory $payload
    Write-Utf8 (Join-Path $payload 'fixture.txt') 'original'
    $manifest = @{ version = '1.2.3'; target = $context.Target; commit = 'fixture'; files = @{
        'fixture.txt' = (Get-FileHash -LiteralPath (Join-Path $payload 'fixture.txt')).Hash
    }}
    Write-Utf8 (Join-Path $payload 'payload-manifest.json') ($manifest | ConvertTo-Json -Depth 4)
    $null = Assert-Payload $context $payload
    Write-Utf8 (Join-Path $payload 'fixture.txt') 'changed'
    $rejected = $false
    try { $null = Assert-Payload $context $payload } catch { $rejected = $true }
    if (!$rejected) { throw 'Changed payload was accepted.' }
    Write-Utf8 (Join-Path $payload 'fixture.txt') 'original'
    Write-Utf8 (Join-Path $payload 'unlisted.txt') 'extra'
    $rejected = $false
    try { $null = Assert-Payload $context $payload } catch { $rejected = $true }
    if (!$rejected) { throw 'Unlisted payload file was accepted.' }
    $python = (Get-Command python -ErrorAction Stop).Source
    $rejected = $false
    try { Invoke-Checked $python @('-c', 'raise SystemExit(7)') } catch { $rejected = $true }
    if (!$rejected) { throw 'Native command failure was ignored.' }
    # GitHub's pwsh wrapper propagates LASTEXITCODE; the deliberate failure above
    # was handled by this test, so do not report it as the script's result.
    $global:LASTEXITCODE = 0
    Write-Host 'Release PowerShell contracts passed.'
} finally {
    if (Test-Path -LiteralPath $temporary) { Remove-Item -LiteralPath $temporary -Recurse -Force }
}
