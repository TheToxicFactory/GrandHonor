[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$SetupPath,
    [Parameter(Mandatory = $true)][string]$PayloadDirectory,
    [string]$OutputDirectory = 'obj/qa/lifecycle',
    [switch]$DisposableEnvironment
)
# Installs into the product's fixed Program Files location. Only run in a disposable
# elevated Windows VM/CI runner. Refuses an existing installation or settings file.
# This does not start the resident host or install vendor drivers/BIOS.
$ErrorActionPreference = 'Stop'
if (-not [Runtime.InteropServices.RuntimeInformation]::IsOSPlatform([Runtime.InteropServices.OSPlatform]::Windows)) {
    throw 'The installation smoke requires Windows.'
}
if (-not $DisposableEnvironment -and $env:GITHUB_ACTIONS -ne 'true') {
    throw 'Use an isolated Windows VM and pass -DisposableEnvironment. This script installs and uninstalls GrandHonor.'
}
$principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) { throw 'An elevated disposable Windows session is required.' }
$setupFile = (Resolve-Path -LiteralPath $SetupPath).Path
$payloadRoot = (Resolve-Path -LiteralPath $PayloadDirectory).Path
$outputPath = [IO.Path]::GetFullPath($OutputDirectory)
New-Item -ItemType Directory -Force -Path $outputPath | Out-Null
$installRoot = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'GrandHonor'
$settingsPath = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'GrandHonor/settings.json'
$registryPath = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\GrandHonor_is1'
$appPathsKey = 'SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\GrandHonor.exe'
$baseKey = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry64)
function Read-Registration {
    $key = $baseKey.OpenSubKey($registryPath)
    if ($null -eq $key) { return $null }
    try { return [ordered]@{ DisplayVersion = $key.GetValue('DisplayVersion'); InstallLocation = $key.GetValue('InstallLocation'); UninstallString = $key.GetValue('UninstallString') } }
    finally { $key.Dispose() }
}
if ((Test-Path -LiteralPath $installRoot) -or $null -ne (Read-Registration) -or (Test-Path -LiteralPath $settingsPath)) {
    $baseKey.Dispose()
    throw 'Existing GrandHonor files, registration or settings found. Refusing to modify that installation.'
}
$repository = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$version = [regex]::Match((Get-Content -Raw -LiteralPath (Join-Path $repository 'Cargo.toml')), '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
if (-not $version) { throw 'Workspace version is missing.' }
$shortcut = Join-Path ([Environment]::GetFolderPath('CommonPrograms')) "GrandHonor $version.lnk"
$identity = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$taskName = "GrandHonor Startup $identity"
$cases = [Collections.Generic.List[object]]::new()
$report = [ordered]@{
    schemaVersion = 1; status = 'running'; version = $version
    setupSha256 = (Get-FileHash -LiteralPath $setupFile -Algorithm SHA256).Hash.ToLowerInvariant()
    os = [Environment]::OSVersion.VersionString
    scope = 'Disposable Windows clean install, missing-file repair, payload/registration/shortcut checks, refusal to uninstall with unresolved legacy recovery, and successful uninstall with settings preserved. Resident host and autostart are not launched.'
    notCovered = @('A/B application update and rollback', 'startup failure', 'cancel', 'disk-full', 'partial copy', 'Explorer restart', 'firmware', 'physical Windows 11 acceptance')
    cases = @(); error = $null
}
$ownedInstall = $false
$seededSettings = $false
$script:activeInstallerPid = $null
function Save-Report {
    $report.cases = @($cases.ToArray())
    $report | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $outputPath 'result.json') -Encoding utf8
}
function Invoke-Installer([string]$Executable, [string[]]$Arguments, [string]$Stage, [switch]$ExpectFailure) {
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $Executable
    $start.UseShellExecute = $false
    $start.WorkingDirectory = $outputPath # Deliberately not the checkout or executable directory.
    foreach ($argument in $Arguments) { [void]$start.ArgumentList.Add($argument) }
    $process = [Diagnostics.Process]::Start($start)
    $script:activeInstallerPid = $process.Id
    try {
        if (-not $process.WaitForExit(120000)) { throw "$Stage timed out; logs retained. No process was force-terminated." }
        $script:activeInstallerPid = $null
        $script:lastInstallerExitCode = $process.ExitCode
        if ($ExpectFailure -and $process.ExitCode -eq 0) { throw "$Stage unexpectedly succeeded." }
        if (-not $ExpectFailure -and $process.ExitCode -ne 0) { throw "$Stage returned $($process.ExitCode)." }
    } finally { $process.Dispose() }
}
function Assert-Settings {
    $settings = Get-Content -Raw -LiteralPath $settingsPath | ConvertFrom-Json
    if ($settings.settings.QaSentinel -ne 'lifecycle-owned-fixture') { throw 'The user settings sentinel was not preserved.' }
}
function Assert-Installed([string]$Stage) {
    $compared = 0
    foreach ($file in (Get-ChildItem -LiteralPath $payloadRoot -File -Recurse)) {
        $relative = [IO.Path]::GetRelativePath($payloadRoot, $file.FullName)
        $installed = Join-Path $installRoot $relative
        if (-not (Test-Path -LiteralPath $installed -PathType Leaf)) { throw "Missing installed payload file: $relative" }
        if ((Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath $installed -Algorithm SHA256).Hash) { throw "Installed payload differs: $relative" }
        $compared++
    }
    $registration = Read-Registration
    if ($null -eq $registration -or $registration.DisplayVersion -ne $version) { throw 'Installed DisplayVersion does not match the candidate.' }
    if (-not (Test-Path -LiteralPath $shortcut -PathType Leaf)) { throw 'Versioned Start menu shortcut is missing.' }
    if ($null -ne (Get-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue)) { throw 'A startup task was installed although it was explicitly deselected.' }
    Assert-Settings
    $cases.Add([pscustomobject]@{ id = $Stage; status = 'passed'; comparedPayloadFiles = $compared; registration = $registration; shortcut = $shortcut; settingsPreserved = $true })
    Save-Report
}
try {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $settingsPath) | Out-Null
    [IO.File]::WriteAllText($settingsPath, '{"format":"GrandHonor settings","settings":{"Language":"en","QaSentinel":"lifecycle-owned-fixture"}}', [Text.UTF8Encoding]::new($false))
    $seededSettings = $true
    $ownedInstall = $true
    $commonArguments = @('/SP-', '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/LANG=english', '/TASKS=!startup,!desktopicon')
    Invoke-Installer $setupFile ($commonArguments + "/LOG=$(Join-Path $outputPath 'install.log')") 'clean install'
    Assert-Installed 'clean_install'
    Remove-Item -LiteralPath (Join-Path $installRoot 'GrandHonor.Panel.exe')
    Invoke-Installer $setupFile ($commonArguments + "/LOG=$(Join-Path $outputPath 'repair.log')") 'missing-file repair'
    Assert-Installed 'repair_missing_panel'
    # This legacy format has no scheme identity. Production code deliberately performs
    # no CPU write for it; it must retain the record and refuse destructive uninstall.
    $settings = Get-Content -Raw -LiteralPath $settingsPath | ConvertFrom-Json
    $settings.settings | Add-Member -NotePropertyName 'CpuCapOriginalAc' -NotePropertyValue 90
    $settings | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $settingsPath -Encoding utf8
    Invoke-Installer (Join-Path $installRoot 'unins000.exe') @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=$(Join-Path $outputPath 'uninstall-blocked.log')") 'uninstall with unresolved legacy recovery' -ExpectFailure
    $settings = Get-Content -Raw -LiteralPath $settingsPath | ConvertFrom-Json
    if ($settings.settings.CpuCapOriginalAc -ne 90) { throw 'Refused uninstall lost its recovery record.' }
    Assert-Installed 'uninstall_refused_with_recovery_preserved'
    if (-not (Test-Path -LiteralPath (Join-Path $installRoot 'unins000.exe'))) { throw 'Refused uninstall removed its retry path.' }
    $report.refusedUninstallExitCode = $script:lastInstallerExitCode
    # Remove only this test's artificial legacy value, then exercise normal uninstall.
    $settings.settings.PSObject.Properties.Remove('CpuCapOriginalAc')
    $settings | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $settingsPath -Encoding utf8
    Invoke-Installer (Join-Path $installRoot 'unins000.exe') @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=$(Join-Path $outputPath 'uninstall.log')") 'uninstall'
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    $ownedExecutables = @('GrandHonor.exe', 'GrandHonor.Panel.exe', 'unins000.exe')
    while (@($ownedExecutables | Where-Object { Test-Path -LiteralPath (Join-Path $installRoot $_) }).Count -gt 0 -and [DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 200 }
    foreach ($name in $ownedExecutables) {
        if (Test-Path -LiteralPath (Join-Path $installRoot $name)) { throw "Uninstall retained $name" }
    }
    if ($null -ne (Read-Registration) -or (Test-Path -LiteralPath $shortcut)) { throw 'Uninstall retained registration or the versioned shortcut.' }
    $appKey = $baseKey.OpenSubKey($appPathsKey)
    if ($null -ne $appKey) { $appKey.Dispose(); throw 'Uninstall retained the application-path registration.' }
    if ($null -ne (Get-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue)) { throw 'Uninstall retained a startup task.' }
    Assert-Settings
    $cases.Add([pscustomobject]@{ id = 'uninstall'; status = 'passed'; registrationRemoved = $true; shortcutsRemoved = $true; settingsPreserved = $true })
    $ownedInstall = $false
    $report.status = 'passed'
} catch {
    $report.status = 'failed'
    $report.error = $_.Exception.Message
    if ($null -ne $script:activeInstallerPid) {
        $report.cleanupDeferredForProcess = $script:activeInstallerPid
    } elseif ($ownedInstall -and (Test-Path -LiteralPath (Join-Path $installRoot 'unins000.exe'))) {
        try { Invoke-Installer (Join-Path $installRoot 'unins000.exe') @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART') 'failure cleanup' }
        catch { $report.cleanupError = $_.Exception.Message }
    }
} finally {
    Save-Report
    $baseKey.Dispose()
    # Remove only the fixture file created here, after the preservation assertion.
    if ($seededSettings -and $null -eq $script:activeInstallerPid -and (Test-Path -LiteralPath $settingsPath)) { Remove-Item -LiteralPath $settingsPath }
}
Write-Output "Installation smoke: $($report.status) ($(Join-Path $outputPath 'result.json'))"
if ($report.status -ne 'passed') { exit 1 }
