# The optional browser package ships only the runtime files and redistributable RIFE weights.
function Copy-BrowserExtension([string]$Destination) {
    $source = $env:GRANDHONOR_EXTENSION_DIR
    if (!$source) { return }
    $files = @(
        'manifest.json', 'background.js', 'content.css', 'content.js', 'fgcore.js',
        'framegen.js', 'liveaction.js', 'overlay.html', 'overlay.js', 'presets.js',
        'rife.js', 'models\rife.json', 'models\rife.bin'
    )
    $target = Join-Path $Destination 'BrowserVsr'
    $null = New-Item -ItemType Directory -Force -Path (Join-Path $target 'models')
    foreach ($file in $files) {
        Copy-Item -LiteralPath (Join-Path $source $file) -Destination (Join-Path $target $file) -ErrorAction Stop
    }
    Add-Content -LiteralPath (Join-Path $Destination 'THIRD-PARTY-NOTICES.txt') -Encoding utf8 -Value 'RIFE 4.25-lite model weights (Practical-RIFE, hzwer) - MIT - https://github.com/hzwer/Practical-RIFE'
}
