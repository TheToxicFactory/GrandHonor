[CmdletBinding()]
param(
    [string]$OutputPath = 'obj/qa/nfc-capabilities.json'
)
# Read-only PnP/driver inventory. Does not open the NFC device, issue IOCTLs,
# install a driver, read tag contents, or modify EEPROM/configuration/lock bits.
# No network requests or uploads. Device-instance serial portions are omitted.
$ErrorActionPreference = 'Stop'
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
    throw 'NFC inventory requires Windows.'
}

$errors = [Collections.Generic.List[string]]::new()
$devices = @()
$enumerated = $false
try {
    $devices = @(Get-PnpDevice -PresentOnly -ErrorAction Stop | Where-Object {
        $_.InstanceId -match '^ACPI\\NTAG0001\\[^\\]+$'
    })
    $enumerated = $true
} catch {
    $errors.Add('Windows PnP enumeration failed; absence of NFC was not established.')
}

function Read-DeviceProperty([string]$Instance, [string]$Key) {
    try { return (Get-PnpDeviceProperty -InstanceId $Instance -KeyName $Key -ErrorAction Stop).Data }
    catch { return $null }
}

$inventory = @(foreach ($device in $devices) {
    $driverDate = Read-DeviceProperty $device.InstanceId 'DEVPKEY_Device_DriverDate'
    [ordered]@{
        hardwareId = 'ACPI\NTAG0001'
        name = $device.FriendlyName
        class = $device.Class
        pnpStatus = [string]$device.Status
        problemCode = Read-DeviceProperty $device.InstanceId 'DEVPKEY_Device_ProblemCode'
        service = Read-DeviceProperty $device.InstanceId 'DEVPKEY_Device_Service'
        driverProvider = Read-DeviceProperty $device.InstanceId 'DEVPKEY_Device_DriverProvider'
        driverVersion = Read-DeviceProperty $device.InstanceId 'DEVPKEY_Device_DriverVersion'
        driverDateUtc = if ($null -ne $driverDate) { ([DateTime]$driverDate).ToUniversalTime().ToString('o') } else { $null }
        driverInf = Read-DeviceProperty $device.InstanceId 'DEVPKEY_Device_DriverInfPath'
    }
})

$binary = $null
if (@($inventory | Where-Object { $_.service -eq 'SpbNfcDriver' }).Count -gt 0) {
    # Inspect only the expected system driver file; do not follow a service
    # ImagePath into an arbitrary location or execute anything from it.
    $driverPath = Join-Path ([Environment]::GetFolderPath('Windows')) 'System32\drivers\SpbNfcDriver.sys'
    try {
        $file = Get-Item -LiteralPath $driverPath -ErrorAction Stop
        $signature = Get-AuthenticodeSignature -LiteralPath $driverPath
        $binary = [ordered]@{
            name = 'SpbNfcDriver.sys'
            size = $file.Length
            sha256 = (Get-FileHash -LiteralPath $driverPath -Algorithm SHA256).Hash.ToLowerInvariant()
            fileVersion = $file.VersionInfo.FileVersion
            signatureStatus = [string]$signature.Status
            signer = if ($null -ne $signature.SignerCertificate) { $signature.SignerCertificate.Subject } else { $null }
            signatureNote = 'Reported by Get-AuthenticodeSignature; a missing embedded signature alone does not disprove catalog signing.'
        }
    } catch {
        $errors.Add('Could not inspect the installed SpbNfcDriver.sys binary.')
    }
}

$result = [ordered]@{
    schemaVersion = 1
    collectedUtc = [DateTime]::UtcNow.ToString('o')
    windowsVersion = [Environment]::OSVersion.VersionString
    powerShellVersion = $PSVersionTable.PSVersion.ToString()
    enumerationSucceeded = $enumerated
    detected = if ($enumerated) { $devices.Count -gt 0 } else { $null }
    devices = @($inventory)
    driverBinary = $binary
    tagAccessAttempted = $false
    contentReadTested = $false
    canWrite = $null
    physicalTapObserved = $false
    scope = 'Read-only PnP and driver inventory. NFC transport, tag model, lock state, NDEF contents, and tap actions remain unverified.'
    errors = @($errors.ToArray())
}
$destination = [IO.Path]::GetFullPath($OutputPath)
$null = New-Item -ItemType Directory -Force -Path ([IO.Path]::GetDirectoryName($destination))
$result | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $destination -Encoding utf8
Write-Output "Saved NFC inventory to $destination"
