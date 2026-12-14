# Keep setup and portable notices identical. Include build dependencies separately
# from the list of native SDKs. Fail the build if Cargo cannot read the locked graph.
function Write-ThirdPartyNotices([string]$Destination) {
    $metadata = & $cargoPath metadata --locked --format-version 1 --filter-platform x86_64-pc-windows-msvc --manifest-path (Join-Path $root 'Cargo.toml')
    if ($LASTEXITCODE -ne 0) { throw 'Could not enumerate Rust dependencies.' }
    $meta = $metadata | ConvertFrom-Json
    $packages = @($meta.packages | Where-Object source | Sort-Object name, version)
    if (!$packages.Count) { throw 'Missing Rust dependency metadata.' }
    $lines = [Collections.Generic.List[string]]::new()
    $lines.Add('GrandHonor - Rust dependencies for Windows x64, including build tools')
    # Four MIT-only packages omit standalone terms from their published crate.
    # Preserve the attribution from upstream or the exact package metadata.
    $mit = [IO.File]::ReadAllText((Join-Path $root 'LICENSE'))
    $credit = 'Copyright (c) 2026 GrandHonor contributors'
    if (!$mit.Contains($credit)) { throw 'Check the bundled MIT template.' }
    $credits = @{
        'convert_case 0.4.0' = 'Copyright (c) 2025 rutrum (David Purdum)'
        'simd_helpers 0.1.0' = 'Copyright (c) 2019 Luca Barbato'
        'seahash 4.1.0' = 'Authors listed in the MIT package: ticki and Tom Almeida'
        'taffy 0.9.0' = 'Copyright remains with the original authors. Forked from stretch, copyright 2018 Visly Inc.'
    }
    $apache = [Collections.Generic.List[string]]::new()
    $texts = [Collections.Specialized.OrderedDictionary]::new()
    foreach ($package in $packages) {
        $label = "$($package.name) $($package.version)"
        $url = "https://crates.io/crates/$($package.name)/$($package.version)"
        $lines.Add("$label - $($package.license) - $url")
        $folder = Split-Path -Parent $package.manifest_path
        $files = Get-ChildItem -LiteralPath $folder -File -Recurse | Where-Object {
            $_.Name -match '^(LICENSE|LICENCE|COPYING|NOTICE)([-._].*)?$' -and $_.Extension -notin '.rs','.toml'
        } | Sort-Object FullName
        if (!$files) {
            if ($credits.ContainsKey($label)) {
                $lines.Add($mit.Replace($credit, $credits[$label]))
            } elseif ($package.license -match 'Apache-2.0') {
                $apache.Add($label)
            } else {
                throw "Missing third-party notice for $label"
            }
        }
        foreach ($file in $files) {
            $text = [IO.File]::ReadAllText($file.FullName).Trim()
            if (!$text) { continue }
            if (!$texts.Contains($text)) { $texts.Add($text, [Collections.Generic.List[string]]::new()) }
            $texts[$text].Add($label)
        }
    }
    $lines.Add('')
    $lines.Add('Windows SDK packages used to build the panel')
    foreach ($sdk in ([xml](Get-Content -Raw -LiteralPath (Join-Path $root 'ui/native/packages.config'))).packages.package) {
        $lines.Add("$($sdk.id) $($sdk.version) - https://www.nuget.org/packages/$($sdk.id)/$($sdk.version)")
    }
    $lines.Add('SDK dependency declared by WinUI and Foundation, not copied into the application: Microsoft.WindowsAppSDK.Base 2.0.4 - https://www.nuget.org/packages/Microsoft.WindowsAppSDK.Base/2.0.4')
    if ($apache.Count) {
        $terms = $texts.Keys | Where-Object { $_ -match 'Apache License\s+Version 2\.0' -and $_ -match 'END OF TERMS AND CONDITIONS' } | Select-Object -First 1
        if (!$terms) { throw 'Missing Apache 2.0 text.' }
        $lines.Add('Apache License 2.0 (text below): ' + ($apache -join ', '))
    }
    foreach ($entry in $texts.GetEnumerator()) {
        $lines.Add('')
        $lines.Add('---- ' + ($entry.Value -join ', ') + ' ----')
        $lines.Add($entry.Key)
    }
    [IO.File]::WriteAllLines($Destination, $lines, [Text.UTF8Encoding]::new($true))
}
