# The optional browser package ships only the runtime files and the weights it runs: RIFE for
# frame generation and the LiveAction SPAN model for NPU upscaling, with its licence and notice.
function Copy-BrowserExtension([string]$Destination, [switch]$WithoutBrowser) {
    if ($WithoutBrowser) { return }
    $source = Join-Path $PSScriptRoot '..\browser'
    if ($env:GRANDHONOR_EXTENSION_DIR -and
        (Resolve-Path -LiteralPath $env:GRANDHONOR_EXTENSION_DIR -ErrorAction Stop).Path -ne (Resolve-Path -LiteralPath $source).Path) {
        throw 'Use the bundled browser directory or clear GRANDHONOR_EXTENSION_DIR.'
    }
    $files = @(
        'manifest.json', 'background.js', 'content.css', 'content.js', 'fgcore.js',
        'framegen.js', 'liveaction.js', 'overlay.html', 'overlay.js', 'presets.js',
        'rife.js', 'models\rife.json', 'models\rife.bin',
        'models\liveaction-webnn.json', 'models\liveaction-webnn.bin',
        'models\liveaction-webnn-LICENSE.txt', 'models\liveaction-webnn-NOTICE.txt',
        'models\liveaction-webnn-CHANGES.txt'
    )
    $target = Join-Path $Destination 'BrowserVsr'
    $null = New-Item -ItemType Directory -Force -Path (Join-Path $target 'models')
    foreach ($file in $files) {
        Copy-Item -LiteralPath (Join-Path $source $file) -Destination (Join-Path $target $file) -ErrorAction Stop
    }
    Add-Content -LiteralPath (Join-Path $Destination 'THIRD-PARTY-NOTICES.txt') -Encoding utf8 -Value 'RIFE 4.25-lite model weights (Practical-RIFE, hzwer) - MIT - https://github.com/hzwer/Practical-RIFE'
    $mit = [IO.File]::ReadAllText((Join-Path $PSScriptRoot '..\LICENSE'))
    if (!$mit.Contains('Copyright (c) 2026 GrandHonor contributors')) { throw 'Check the RIFE attribution before packaging.' }
    Add-Content -LiteralPath (Join-Path $Destination 'THIRD-PARTY-NOTICES.txt') -Encoding utf8 -Value ($mit.Replace('Copyright (c) 2026 GrandHonor contributors', 'Copyright (c) 2021 hzwer'))
    Add-Content -LiteralPath (Join-Path $Destination 'THIRD-PARTY-NOTICES.txt') -Encoding utf8 -Value '2xLiveActionV1_SPAN_490000 model weights (jcj83429) - Apache License 2.0 - https://github.com/jcj83429/upscaling/tree/main/2xLiveActionV1_SPAN - repacked for WebNN without changing the weights; licence and notice in BrowserVsr\models'
}
