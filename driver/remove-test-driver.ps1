<#
.SYNOPSIS
Removes only yap's test device, staged package and the recorded test-certificate trust.
.DESCRIPTION
Run elevated. Leaves the non-exportable signing key in CurrentUser/My for future
builds. Does not change TESTSIGNING, Secure Boot, memory integrity, or reboot.
#>
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$principal = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Run this script from an elevated PowerShell process.'
}
$repo = Split-Path $PSScriptRoot -Parent
$output = Join-Path $repo 'bench/tmp/driver-kernel/TestSigned'
$state = Get-Content -LiteralPath (Join-Path $output 'signing-result.json') -Raw | ConvertFrom-Json
$certificate = New-Object Security.Cryptography.X509Certificates.X509Certificate2($state.publicCertificate)
if ($certificate.Thumbprint -ne $state.certificateThumbprint -or $certificate.Subject -ne 'CN=yap Virtual Mic Local Test') {
    throw 'Test-certificate identity did not match the signing record.'
}
$devices = @(Get-PnpDevice -Class Media | Where-Object {
    $ids = Get-PnpDeviceProperty -InstanceId $_.InstanceId -KeyName DEVPKEY_Device_HardwareIds -ErrorAction SilentlyContinue
    $ids.Data -contains 'ROOT\YapVirtualMic'
})
if ($devices.Count -gt 0) {
    $devcon = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10/Tools/10.0.26100.0/x64/devcon.exe'
    & $devcon remove 'ROOT\YapVirtualMic'
    if ($LASTEXITCODE -notin 0, 1) { throw 'yap test-device removal failed.' }
}
$drivers = @(Get-WindowsDriver -Online -All | Where-Object {
    [IO.Path]::GetFileName($_.OriginalFileName) -ieq 'YapVirtualMic.inf'
})
foreach ($driver in $drivers) {
    if ($driver.Driver -notmatch '^oem\d+\.inf$') { throw 'Unexpected published driver-package name.' }
    & "$env:SystemRoot/System32/pnputil.exe" /delete-driver $driver.Driver
    if ($LASTEXITCODE -notin 0, 3010) { throw "Removal of $($driver.Driver) failed. Certificate trust was retained." }
}
foreach ($store in 'Root', 'TrustedPublisher') {
    $path = "Cert:/LocalMachine/$store/$($certificate.Thumbprint)"
    if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
}
[ordered]@{
    capturedUtc = [DateTime]::UtcNow.ToString('o')
    removedDeviceInstances = @($devices | Select-Object -ExpandProperty InstanceId)
    removedDriverPackages = @($drivers | Select-Object -ExpandProperty Driver)
    removedCertificateThumbprint = $certificate.Thumbprint
    bootSettingsChanged = $false
    rebootPerformed = $false
} | ConvertTo-Json -Depth 5 | Set-Content -Encoding UTF8 (Join-Path $output 'removal-result.json')
