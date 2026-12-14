param([Parameter(Mandatory)][string]$Output)
$ErrorActionPreference = 'Stop'
$packages = ([xml](Get-Content "$PSScriptRoot/packages.config" -Raw)).packages.package
$cache = if ($env:NUGET_PACKAGES) { $env:NUGET_PACKAGES } else { "$HOME/.nuget/packages" }
$paths = @{}
foreach ($p in $packages) {
    $paths[$p.id] = Join-Path $cache "$($p.id)/$($p.version)"
}
if ($paths.Values | Where-Object { !(Test-Path $_) }) {
    $cache = Join-Path $Output 'packages'
    & nuget restore "$PSScriptRoot/packages.config" -PackagesDirectory $cache -Source https://api.nuget.org/v3/index.json -NonInteractive
    if ($LASTEXITCODE) { throw 'WinUI SDK restore failed' }
    foreach ($p in $packages) { $paths[$p.id] = Join-Path $cache "$($p.id).$($p.version)" }
}
$ui = $paths['Microsoft.WindowsAppSDK.WinUI']
$inputs = @("$ui/metadata", "$($paths['Microsoft.WindowsAppSDK.InteractiveExperiences'])/metadata/10.0.18362.0",
    "$($paths['Microsoft.WindowsAppSDK.Foundation'])/metadata", "$($paths['Microsoft.Web.WebView2'])/lib/Microsoft.Web.WebView2.Core.winmd")
$argsList = @('-in','sdk','-out',$Output)
foreach ($inputFile in $inputs) { $argsList += @('-in',$inputFile) }
& "$($paths['Microsoft.Windows.CppWinRT'])/bin/cppwinrt.exe" @argsList
if ($LASTEXITCODE) { throw 'C++/WinRT projection failed' }
Copy-Item "$ui/include/microsoft.ui.xaml.window.h" $Output -Force
Copy-Item "$ui/include/microsoft.ui.xaml.media.dxinterop.h" $Output -Force
