# Called only by the tag-only release job. Existing assets must match; never replace them.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$context = Get-ReleaseContext
$tag = $env:GITHUB_REF_NAME
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:GITHUB_REF -ne "refs/tags/$tag") { throw 'Publication is restricted to the tag workflow.' }
if ($tag -ne "v$($context.Version)") { throw 'Version tag does not match Cargo.toml.' }
$dist = $context.Dist
$provenance = Get-Content -Raw -LiteralPath (Join-Path $dist 'release-provenance.json') | ConvertFrom-Json
if ($provenance.source_commit -ne $context.Commit -or $provenance.version -ne $context.Version) { throw 'Release provenance does not match this checkout.' }
$files = @('GrandHonor-Setup-x64.exe', 'GrandHonor-win-x64.zip', 'GrandHonor-sbom.cdx.json', 'dependency-audit.json', 'release-provenance.json', 'SHA256SUMS.txt')
$seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
foreach ($line in (Get-Content -LiteralPath (Join-Path $dist 'SHA256SUMS.txt'))) {
    if ($line -notmatch '^([0-9a-f]{64})  ([A-Za-z0-9._-]+)$') { throw 'Invalid checksum manifest.' }
    $name = $Matches[2]; $expectedHash = $Matches[1]
    if ($name -cnotin $files[0..4] -or !$seen.Add($name)) { throw 'Checksum manifest contains an unexpected or duplicate artifact.' }
    if ((Get-FileHash -LiteralPath (Join-Path $dist $name) -Algorithm SHA256).Hash -ne $expectedHash) { throw "Artifact hash mismatch: $name" }
}
if ($seen.Count -ne 5) { throw 'Checksum manifest omits a required release artifact.' }
$response = (& gh api "repos/$($env:GITHUB_REPOSITORY)/releases/tags/$tag" --include 2>&1 | Out-String).Replace("`r`n", "`n")
$apiExit = $LASTEXITCODE
if ($response -notmatch '(?m)^HTTP/\S+\s+(\d{3})') { throw 'Release lookup returned no HTTP status; publication stopped.' }
$status = [int]$Matches[1]
if ($apiExit -eq 0 -and $status -eq 200) {
    $bodyStart = $response.IndexOf("`n`n")
    if ($bodyStart -lt 0) { throw 'Release lookup returned no JSON body.' }
    $release = $response.Substring($bodyStart + 2) | ConvertFrom-Json
    $download = Join-Path $env:RUNNER_TEMP "GrandHonor-release-compare-$($env:GITHUB_RUN_ID)"
    Reset-OwnedDirectory $download
    try {
        foreach ($name in $files) {
            $asset = @($release.assets | Where-Object name -eq $name)
            if ($asset.Count -ne 1) { throw "Existing release is missing a unique $name." }
            Invoke-Checked 'gh' @('release', 'download', $tag, '--repo', $env:GITHUB_REPOSITORY, '--pattern', $name, '--dir', $download)
            if ((Get-FileHash -LiteralPath (Join-Path $download $name) -Algorithm SHA256).Hash -ne
                (Get-FileHash -LiteralPath (Join-Path $dist $name) -Algorithm SHA256).Hash) {
                throw "Existing release $name differs from this build. Published bytes were left unchanged."
            }
        }
    } finally { Remove-Item -LiteralPath $download -Recurse -Force }
    Write-Host 'Existing release digests and provenance match exactly.'
} else {
    if ($status -ne 404) { throw "Release lookup failed (HTTP $status); publication stopped." }
    $lines = Get-Content -LiteralPath (Join-Path $context.Root 'RELEASE_NOTES.md') -Encoding UTF8
    if ($lines[0] -ne "# GrandHonor $($context.Version)") { throw 'RELEASE_NOTES.md does not start with the release version.' }
    $end = 1
    while ($end -lt $lines.Count -and $lines[$end] -notmatch '^#{1,2} ') { $end++ }
    $notes = Join-Path $env:RUNNER_TEMP 'GrandHonor-release-notes.md'
    Write-Utf8 $notes (($lines[1..($end - 1)] -join "`n").Trim() + "`n")
    $paths = @($files | ForEach-Object { Join-Path $dist $_ })
    Invoke-Checked 'gh' (@('release', 'create', $tag, '--verify-tag', '--repo', $env:GITHUB_REPOSITORY, '--title', "GrandHonor $tag", '--notes-file', $notes) + $paths)
}
