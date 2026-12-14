param([string]$OutputDirectory = '', [switch]$WithoutBrowser)

$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$cargoToml = Get-Content -Raw -LiteralPath (Join-Path $root 'Cargo.toml')
if ($cargoToml -notmatch '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"') {
    throw 'Could not determine version from Cargo.toml.'
}
$version = $Matches[1]

$payload = Join-Path $root "obj\installer-runtime-$version"
$target = Join-Path $root 'target'

# Inno Setup 7 first: a runner image may also carry Inno Setup 6 on PATH, which lacks the
# Windows 11 wizard features and the Chinese messages this script uses.
$iscc = @(Join-Path $env:ProgramFiles 'Inno Setup 7\ISCC.exe'
    Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 7\ISCC.exe') |
    Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (!$iscc) {
    $compiler = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($compiler -and (Split-Path -Parent $compiler.Source) -match 'Inno Setup 7') { $iscc = $compiler.Source }
}
if (!$iscc) { throw 'Inno Setup 7 is required.' }

$cargoCommand = Get-Command cargo -ErrorAction SilentlyContinue
$cargo = if ($cargoCommand) { $cargoCommand.Source } else { Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }
if (!(Test-Path -LiteralPath $cargo -PathType Leaf)) { throw 'Rust Cargo was not found.' }
$env:PATH = "$(Split-Path -Parent $cargo);$env:PATH"
$cargoPath = $cargo

. (Join-Path $root 'installer\notices.ps1')
. (Join-Path $root 'installer\browser-extension.ps1')

& $cargo build --locked --release -p grandhonor-panel --features winui --target-dir $target
if ($LASTEXITCODE -ne 0) { throw 'Panel build failed.' }

$panelInput = Join-Path $target 'release\grandhonor-panel.exe'
$panelHash = (Get-FileHash -LiteralPath $panelInput -Algorithm SHA256).Hash
$env:GRANDHONOR_PANEL_HASH = $panelHash

& $cargo build --locked --profile host-release -p grandhonor --target-dir $target
if ($LASTEXITCODE -ne 0) { throw 'Host build failed.' }


if (Test-Path -LiteralPath $payload) {
    $existingPayload = Get-Item -LiteralPath $payload -Force
    $expectedPayload = [IO.Path]::GetFullPath($payload)
    if (!$existingPayload.PSIsContainer -or $existingPayload.FullName -ne $expectedPayload -or
        ($existingPayload.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        ($existingPayload.Parent.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Installer payload is not a regular directory: $payload"
    }
    Remove-Item -LiteralPath $existingPayload.FullName -Recurse -Force
}
$null = New-Item -ItemType Directory -Path $payload -Force

$hostExe = Join-Path $payload 'GrandHonor.exe'
$panelExe = Join-Path $payload 'GrandHonor.Panel.exe'
Copy-Item -LiteralPath (Join-Path $target 'host-release\grandhonor.exe') -Destination $hostExe -Force
Copy-Item -LiteralPath $panelInput -Destination $panelExe -Force
Copy-Item -LiteralPath (Join-Path $root 'LICENSE') -Destination (Join-Path $payload 'LICENSE.txt') -Force
Copy-Item -LiteralPath (Join-Path $root 'Assets\GrandHonor.ico') -Destination (Join-Path $payload 'GrandHonor.ico') -Force
Write-ThirdPartyNotices (Join-Path $payload 'THIRD-PARTY-NOTICES.txt')
Copy-BrowserExtension $payload -WithoutBrowser:$WithoutBrowser

$hostHash = (Get-FileHash -LiteralPath $hostExe -Algorithm SHA256).Hash
$spec = Join-Path $PSScriptRoot 'GrandHonor.iss'
$branding = Join-Path $root 'obj\installer-branding'
& (Join-Path $PSScriptRoot 'theme.ps1') -OutputDirectory $branding
$outputOption = @()
if ($OutputDirectory) {
    $outputPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
    $null = New-Item -ItemType Directory -Path $outputPath -Force
    $outputOption = @("/O$outputPath")
}
& $iscc @outputOption "/DAppVersion=$version" "/DPayloadDir=$payload" "/DHostHash=$hostHash" "/DPanelHash=$panelHash" "/DBrandDir=$branding" $spec
if ($LASTEXITCODE -ne 0) { throw 'Installer compilation failed.' }
