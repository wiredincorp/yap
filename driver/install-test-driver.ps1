<#
.SYNOPSIS
Trusts/stages the test package, and creates the root device when test mode is active.
.DESCRIPTION
Run elevated after sign-test-driver.ps1. -EnableTestSigning requests the supported
TESTSIGNING boot option when it is inactive. Never disables Secure Boot or memory
integrity, enables nointegritychecks, changes audio defaults, or reboots.
#>
[CmdletBinding()]
param([switch]$EnableTestSigning)
$ErrorActionPreference = 'Stop'
$principal = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Run this script from an elevated PowerShell process.'
}
$repo = Split-Path $PSScriptRoot -Parent
$output = Join-Path $repo 'bench/tmp/driver-kernel/TestSigned'
$state = Get-Content -LiteralPath (Join-Path $output 'signing-result.json') -Raw | ConvertFrom-Json
$resultPath = Join-Path $output 'installation-result.json'
$result = [ordered]@{
    capturedUtc = [DateTime]::UtcNow.ToString('o')
    status = 'preflight'
    certificateThumbprint = $state.certificateThumbprint
    trustAdded = @()
    staged = $false
    deviceCreated = $false
    driverLoaded = $false
    rebootPerformed = $false
    commands = @()
}
function Invoke-Native([string]$Name, [string]$Executable, [string[]]$Arguments) {
    $lines = @(& $Executable @Arguments 2>&1 | ForEach-Object { "$_" })
    $code = $LASTEXITCODE
    $text = $lines -join [Environment]::NewLine
    $text | Set-Content -Encoding UTF8 (Join-Path $output "$Name.log")
    $result.commands += [ordered]@{ step = $Name; exitCode = $code; output = $text }
    Write-Host $text
    return $code
}

try {
    $publicCert = New-Object Security.Cryptography.X509Certificates.X509Certificate2($state.publicCertificate)
    if ($publicCert.Thumbprint -ne $state.certificateThumbprint -or $publicCert.Subject -ne 'CN=yap Virtual Mic Local Test') {
        throw 'Public test certificate did not match the signing record.'
    }
    $result.certificateSubject = $publicCert.Subject
    foreach ($artifact in $state.artifacts) {
        if ((Get-FileHash -LiteralPath (Join-Path $state.package $artifact.name)).Hash -ne $artifact.sha256) {
            throw "Test-signed package changed: $($artifact.name). Sign again before installing."
        }
    }
    $secureBoot = Get-ItemProperty 'HKLM:/SYSTEM/CurrentControlSet/Control/SecureBoot/State' -ErrorAction SilentlyContinue
    $result.secureBootEnabled = ($secureBoot.UEFISecureBootEnabled -eq 1)
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class YapInstallCodeIntegrity {
    [StructLayout(LayoutKind.Sequential)] public struct Info { public UInt32 Length; public UInt32 Options; }
    [DllImport("ntdll.dll")] public static extern Int32 NtQuerySystemInformation(Int32 InformationClass, ref Info Information, UInt32 Length, out UInt32 ReturnLength);
}
'@
    $ci = New-Object YapInstallCodeIntegrity+Info
    $ci.Length = 8
    $length = 0
    $query = [YapInstallCodeIntegrity]::NtQuerySystemInformation(103, [ref]$ci, 8, [ref]$length)
    if ($query -ne 0) { throw "Cannot determine active code-integrity policy: $query" }
    $result.codeIntegrityOptions = '0x{0:X}' -f $ci.Options
    $result.testSigningActive = (($ci.Options -band 2) -ne 0)
    $result.hvciActive = (($ci.Options -band 0x400) -ne 0)
    foreach ($store in 'Root', 'TrustedPublisher') {
        $path = "Cert:/LocalMachine/$store/$($publicCert.Thumbprint)"
        if (-not (Test-Path -LiteralPath $path)) {
            Import-Certificate -FilePath $state.publicCertificate -CertStoreLocation "Cert:/LocalMachine/$store" | Out-Null
            $result.trustAdded += "LocalMachine/$store"
        }
    }
    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10'
    $signtool = Join-Path $kits 'bin/10.0.26100.0/x64/signtool.exe'
    $binary = Join-Path $state.package 'YapVirtualMic.sys'
    $catalog = Join-Path $state.package 'YapVirtualMic.cat'
    if ((Invoke-Native 'verify-binary' $signtool @('verify', '/pa', '/v', $binary)) -ne 0) { throw 'Embedded test signature verification failed.' }
    if ((Invoke-Native 'verify-catalog' $signtool @('verify', '/pa', '/v', $catalog)) -ne 0) { throw 'Catalog test signature verification failed.' }
    if ((Invoke-Native 'verify-catalog-member' $signtool @('verify', '/pa', '/v', '/c', $catalog, $binary)) -ne 0) { throw 'Catalog does not authenticate the signed driver binary.' }
    $inf = Join-Path $state.package 'YapVirtualMic.inf'
    $stageCode = Invoke-Native 'stage-driver' "$env:SystemRoot/System32/pnputil.exe" @('/add-driver', $inf)
    if ($stageCode -notin 0, 3010) { throw "Driver Store staging failed: $stageCode" }
    $result.staged = $true
    $result.publishedInf = @(Get-WindowsDriver -Online -All | Where-Object {
        [IO.Path]::GetFileName($_.OriginalFileName) -ieq 'YapVirtualMic.inf'
    } | Select-Object -ExpandProperty Driver)
    if (-not $result.testSigningActive) {
        if ($EnableTestSigning) {
            $bootCode = Invoke-Native 'enable-test-signing' "$env:SystemRoot/System32/bcdedit.exe" @('/set', 'testsigning', 'on')
            if ($bootCode -ne 0) {
                $result.status = 'staged-test-signing-blocked'
                $result.blocker = 'Windows refused TESTSIGNING. See enable-test-signing.log. No root device was created.'
            } else {
                $result.status = 'staged-reboot-required'
                $result.blocker = 'TESTSIGNING is configured but not active until restart. Re-run this script after restart.'
            }
        } else {
            $result.status = 'staged-test-mode-required'
            $result.blocker = 'Driver staged; active test mode is required before creating/loading the root device.'
        }
    } else {
        $existing = @(Get-PnpDevice -Class Media | Where-Object {
            $ids = Get-PnpDeviceProperty -InstanceId $_.InstanceId -KeyName DEVPKEY_Device_HardwareIds -ErrorAction SilentlyContinue
            $ids.Data -contains 'ROOT\YapVirtualMic'
        })
        $devcon = Join-Path $kits 'Tools/10.0.26100.0/x64/devcon.exe'
        $action = if ($existing.Count -eq 0) { 'install' } else { 'update' }
        $installCode = Invoke-Native 'install-device' $devcon @($action, $inf, 'ROOT\YapVirtualMic')
        if ($installCode -notin 0, 1) { throw "Root device installation failed: $installCode" }
        $result.deviceCreated = ($existing.Count -eq 0)
        $result.status = if ($installCode -eq 1) { 'installed-reboot-required' } else { 'installed-verification-required' }
        $devices = @(Get-PnpDevice -Class Media | Where-Object {
            $ids = Get-PnpDeviceProperty -InstanceId $_.InstanceId -KeyName DEVPKEY_Device_HardwareIds -ErrorAction SilentlyContinue
            $ids.Data -contains 'ROOT\YapVirtualMic'
        } | Select-Object Status, FriendlyName, InstanceId, Problem)
        $result.devices = $devices
        $service = Get-CimInstance Win32_SystemDriver -Filter "Name='YapVirtualMic'" -ErrorAction SilentlyContinue
        $result.service = $service | Select-Object Name, State, Started, PathName
        $result.driverLoaded = ($service -and $service.Started -and $service.State -eq 'Running')
        if ($result.driverLoaded -and $devices.Count -gt 0 -and @($devices | Where-Object { $_.Status -ne 'OK' }).Count -eq 0) {
            $result.status = 'loaded'
        }
    }
} catch {
    $result.status = 'failed'
    $result.error = $_.Exception.Message
    throw
} finally {
    $result | ConvertTo-Json -Depth 9 | Set-Content -Encoding UTF8 $resultPath
    Write-Host "Installation record: $resultPath"
    Write-Host "Status: $($result.status)"
}
