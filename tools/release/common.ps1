if ($PSVersionTable.PSVersion.Major -lt 7) { throw 'PowerShell 7 or newer is required.' }
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Invoke-Checked([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "$Program failed with exit code $LASTEXITCODE." }
}

function Write-Utf8([string]$Path, [string]$Text) {
    [IO.File]::WriteAllText($Path, $Text, [Text.UTF8Encoding]::new($false))
}

function Get-ReleaseContext {
    $root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
    $manifest = Join-Path $root 'Cargo.toml'
    $version = [regex]::Match((Get-Content -Raw -LiteralPath $manifest), '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"').Groups[1].Value
    if (!$version) { throw 'Cargo.toml must define a numeric Windows release version.' }
    $cargo = Get-Command cargo -ErrorAction Stop
    $python = Get-Command python -ErrorAction Stop
    $commit = (& git -C $root rev-parse HEAD 2>$null | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or $commit -notmatch '^[0-9a-f]{40}$') { throw 'A Git checkout is required to record release provenance.' }
    $dirty = [bool]((& git -C $root status --porcelain --untracked-files=normal | Out-String).Trim())
    [pscustomobject]@{
        Root = $root; Manifest = $manifest; Version = $version; Commit = $commit; Dirty = $dirty
        Cargo = $cargo.Source; Python = $python.Source; Target = 'x86_64-pc-windows-msvc'
        TargetDirectory = Join-Path $root 'target'; Dist = Join-Path $root 'dist'
        Payload = Join-Path $root 'dist/GrandHonor'; Obj = Join-Path $root 'obj/release'
    }
}

function Reset-OwnedDirectory([string]$Path) {
    $full = [IO.Path]::GetFullPath($Path)
    for ($parent = $full; $parent; $parent = [IO.Path]::GetDirectoryName($parent)) {
        if ((Test-Path -LiteralPath $parent) -and ((Get-Item -LiteralPath $parent -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Refusing a release output below a reparse point: $parent"
        }
    }
    if (Test-Path -LiteralPath $full) { Remove-Item -LiteralPath $full -Recurse -Force }
    $null = New-Item -ItemType Directory -Path $full -Force
}

function Sign-ReleaseFile([string]$Path) {
    $certificate = $env:GRANDHONOR_SIGN_CERT_SHA1
    if (!$certificate) { return }
    if ($certificate -notmatch '^[0-9a-fA-F]{40}$') { throw 'GRANDHONOR_SIGN_CERT_SHA1 must be a certificate thumbprint.' }
    if (!$env:GRANDHONOR_SIGN_TIMESTAMP_URL -or $env:GRANDHONOR_SIGN_TIMESTAMP_URL -notmatch '^https://') {
        throw 'Signed releases require GRANDHONOR_SIGN_TIMESTAMP_URL (HTTPS RFC3161 timestamp service).'
    }
    $signTool = $env:GRANDHONOR_SIGNTOOL_PATH
    if (!$signTool) {
        $command = Get-Command signtool.exe -ErrorAction SilentlyContinue
        if ($command) { $signTool = $command.Source }
        else {
            $sdk = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10/bin'
            $signTool = Get-ChildItem -Path (Join-Path $sdk '*/x64/signtool.exe') -File | Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
        }
    }
    if (!$signTool -or !(Test-Path -LiteralPath $signTool -PathType Leaf)) { throw 'Windows SDK signtool.exe was not found.' }
    Invoke-Checked $signTool @('sign', '/fd', 'SHA256', '/sha1', $certificate, '/tr', $env:GRANDHONOR_SIGN_TIMESTAMP_URL, '/td', 'SHA256', $Path)
    $signature = Get-AuthenticodeSignature -LiteralPath $Path
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $certificate -or !$signature.TimeStamperCertificate) {
        throw "The final Authenticode signature or timestamp is invalid: $Path"
    }
}

function Copy-VerifiedExtension($Context) {
    $source = $env:GRANDHONOR_EXTENSION_DIR
    if (!$source) { return }
    $manifest = Join-Path $source 'GrandHonor-extension.json'
    if (!(Test-Path -LiteralPath $manifest -PathType Leaf)) {
        throw 'An optional extension requires GrandHonor-extension.json with source, version, redistributable=true and a files SHA256 map.'
    }
    $definition = Get-Content -Raw -LiteralPath $manifest | ConvertFrom-Json
    if (!$definition.source -or !$definition.version -or !$definition.license -or !$definition.license_files -or $definition.redistributable -ne $true) { throw 'Incomplete extension provenance, licence texts or redistribution declaration.' }
    $base = [IO.Path]::GetFullPath($source).TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar
    $destination = Join-Path $Context.Payload 'BrowserVsr'
    foreach ($entry in $definition.files.PSObject.Properties) {
        $relative = $entry.Name
        $input = [IO.Path]::GetFullPath((Join-Path $base $relative))
        if ([IO.Path]::IsPathRooted($relative) -or !$input.StartsWith($base, [StringComparison]::OrdinalIgnoreCase) -or
            [IO.Path]::GetFileName($relative) -like 'liveaction-webnn*' -or [IO.Path]::GetFileName($relative) -eq 'intel.js' -or $relative -like '*.pem') {
            throw "Unsupported extension payload path: $relative"
        }
        for ($part = $input; $part; $part = [IO.Path]::GetDirectoryName($part)) {
            if ((Get-Item -LiteralPath $part -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Extension links are not allowed: $relative" }
        }
        if ((Get-FileHash -LiteralPath $input -Algorithm SHA256).Hash -ne $entry.Value) { throw "Extension hash mismatch: $relative" }
        $output = Join-Path $destination $relative
        $null = New-Item -ItemType Directory -Path (Split-Path -Parent $output) -Force
        Copy-Item -LiteralPath $input -Destination $output
    }
    foreach ($licenseFile in $definition.license_files) {
        if ($licenseFile -notin @($definition.files.PSObject.Properties.Name)) { throw "Extension licence text is not in the verified file map: $licenseFile" }
    }
    if (!(Test-Path -LiteralPath (Join-Path $destination 'manifest.json'))) { throw 'The verified extension has no manifest.json.' }
    Copy-Item -LiteralPath $manifest -Destination (Join-Path $destination 'GrandHonor-extension.json')
    $sbomPath = Join-Path $Context.Payload 'SBOM.cdx.json'
    $sbom = Get-Content -Raw -LiteralPath $sbomPath | ConvertFrom-Json
    $extensionRef = 'GrandHonor-BrowserVsr-' + (Get-FileHash -LiteralPath $manifest -Algorithm SHA256).Hash.ToLowerInvariant()
    $sbom.components += [pscustomobject]@{
        type = 'application'; 'bom-ref' = $extensionRef; name = 'GrandHonor BrowserVsr extension'; version = $definition.version; scope = 'required'
        licenses = @(@{ expression = $definition.license }); externalReferences = @(@{ type = 'vcs'; url = $definition.source })
    }
    $sbom.dependencies += [pscustomobject]@{ ref = $extensionRef; dependsOn = @() }
    Write-Utf8 $sbomPath (($sbom | ConvertTo-Json -Depth 40) + "`n")
    Add-Content -LiteralPath (Join-Path $Context.Payload 'THIRD-PARTY-NOTICES.txt') -Encoding utf8 -Value "BrowserVsr extension $($definition.version) - $($definition.license) - $($definition.source); licence texts listed in BrowserVsr/GrandHonor-extension.json"
}

function Assert-Payload($Context, [string]$Directory) {
    $manifest = Get-Content -Raw -LiteralPath (Join-Path $Directory 'payload-manifest.json') | ConvertFrom-Json
    if ($manifest.version -ne $Context.Version -or $manifest.target -ne $Context.Target -or $manifest.commit -ne $Context.Commit) {
        throw 'Payload version, target or source commit differs from this checkout.'
    }
    foreach ($entry in $manifest.files.PSObject.Properties) {
        $path = [IO.Path]::GetFullPath((Join-Path $Directory $entry.Name))
        $base = [IO.Path]::GetFullPath($Directory).TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar
        if (!$path.StartsWith($base, [StringComparison]::OrdinalIgnoreCase) -or [IO.Path]::IsPathRooted($entry.Name)) { throw 'Invalid payload path.' }
        if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $entry.Value) { throw "Payload changed after preparation: $($entry.Name)" }
    }
    $manifestPath = [IO.Path]::GetFullPath((Join-Path $Directory 'payload-manifest.json'))
    $actual = @(Get-ChildItem -LiteralPath $Directory -Recurse -File | Where-Object { $_.FullName -ne $manifestPath })
    if ($actual.Count -ne @($manifest.files.PSObject.Properties).Count) { throw 'Unlisted files appeared in the release payload.' }
    return $manifest
}

function Invoke-AtReleaseRoot($Context, [scriptblock]$Action) {
    # --manifest-path does not change Cargo's config discovery or rustup's
    # directory-based toolchain selection. Keep the caller's location intact.
    Push-Location -LiteralPath $Context.Root
    try { & $Action } finally { Pop-Location }
}

function New-ReleasePayload($Context) {
    Invoke-AtReleaseRoot $Context { New-ReleasePayloadAtRoot $Context }
}

function New-ReleasePayloadAtRoot($Context) {
    $null = New-Item -ItemType Directory -Path $Context.Obj -Force
    $target = Join-Path $Context.TargetDirectory "$($Context.Target)/release"
    $arguments = @('build', '--locked', '--release', '--manifest-path', $Context.Manifest, '--target', $Context.Target, '--target-dir', $Context.TargetDirectory)
    Invoke-Checked $Context.Cargo ($arguments + @('-p', 'grandhonor-panel'))
    Reset-OwnedDirectory $Context.Payload
    $panel = Join-Path $Context.Payload 'GrandHonor.Panel.exe'
    Copy-Item -LiteralPath (Join-Path $target 'grandhonor-panel.exe') -Destination $panel
    Sign-ReleaseFile $panel
    $panelHash = (Get-FileHash -LiteralPath $panel -Algorithm SHA256).Hash
    $oldHash = $env:GRANDHONOR_PANEL_HASH
    try {
        $env:GRANDHONOR_PANEL_HASH = $panelHash
        Invoke-Checked $Context.Cargo ($arguments + @('-p', 'grandhonor'))
    } finally { $env:GRANDHONOR_PANEL_HASH = $oldHash }
    $hostExe = Join-Path $Context.Payload 'GrandHonor.exe'
    Copy-Item -LiteralPath (Join-Path $target 'grandhonor.exe') -Destination $hostExe
    Sign-ReleaseFile $hostExe
    foreach ($file in @($panel, $hostExe)) {
        if ((Get-Item -LiteralPath $file).VersionInfo.FileVersion -ne "$($Context.Version).0") { throw "PE version differs from Cargo.toml: $file" }
    }
    Copy-Item -LiteralPath (Join-Path $Context.Root 'LICENSE') -Destination (Join-Path $Context.Payload 'LICENSE.txt')
    Copy-Item -LiteralPath (Join-Path $Context.Root 'Assets/GrandHonor.ico') -Destination (Join-Path $Context.Payload 'GrandHonor.ico')
    $metadata = & $Context.Cargo metadata --locked --format-version 1 --manifest-path $Context.Manifest --filter-platform $Context.Target | Out-String
    if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata failed.' }
    $metadataPath = Join-Path $Context.Obj 'metadata-windows.json'
    Write-Utf8 $metadataPath $metadata
    Invoke-Checked $Context.Python @((Join-Path $PSScriptRoot 'inventory.py'), '--metadata', $metadataPath, '--output', $Context.Payload,
        '--target', $Context.Target, '--version', $Context.Version, '--commit', $Context.Commit, '--strict-licenses')
    Copy-VerifiedExtension $Context
    $files = [ordered]@{}
    foreach ($file in (Get-ChildItem -LiteralPath $Context.Payload -Recurse -File | Sort-Object FullName)) {
        $relative = [IO.Path]::GetRelativePath($Context.Payload, $file.FullName).Replace('\', '/')
        $files[$relative] = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    $signing = if ($env:GRANDHONOR_SIGN_CERT_SHA1) { $env:GRANDHONOR_SIGN_CERT_SHA1.ToLowerInvariant() } else { 'unsigned' }
    $manifest = [ordered]@{ schema = 1; version = $Context.Version; target = $Context.Target; commit = $Context.Commit; dirty = $Context.Dirty; signing = $signing; files = $files }
    Write-Utf8 (Join-Path $Context.Payload 'payload-manifest.json') (($manifest | ConvertTo-Json -Depth 8) + "`n")
    Write-Host "Prepared $($Context.Payload) ($signing)."
}
