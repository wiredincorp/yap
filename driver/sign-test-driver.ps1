<#
.SYNOPSIS
Test-signs a separate copy of a previously validated Release driver package.
.DESCRIPTION
Creates/reuses a local non-exportable code-signing key in CurrentUser/My. Only
the public certificate is exported. Does not trust the certificate, change boot
settings, install/load a driver, stop audio, or reboot. No timestamp server.
#>
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$build = Join-Path $repo 'bench/tmp/driver-kernel/Release'
$report = Get-Content -LiteralPath (Join-Path $build 'build-result.json') -Raw | ConvertFrom-Json
if (-not $report.codeAnalysisRequested -or $report.codeAnalysisFindings -ne 0) {
    throw 'A Release build with clean WDK analysis is required before test signing.'
}
foreach ($artifact in $report.artifacts) {
    $file = Join-Path $build "package/$($artifact.name)"
    if ((Get-FileHash -LiteralPath $file).Hash -ne $artifact.sha256) {
        throw "Validated Release artifact changed: $($artifact.name). Rebuild before signing."
    }
}
$kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10'
$signtool = Join-Path $kits 'bin/10.0.26100.0/x64/signtool.exe'
$inf2cat = Join-Path $kits 'bin/10.0.26100.0/x86/Inf2Cat.exe'
foreach ($tool in $signtool, $inf2cat) {
    if (-not (Test-Path -LiteralPath $tool)) { throw "WDK tool missing: $tool" }
}

$output = Join-Path $repo 'bench/tmp/driver-kernel/TestSigned'
$package = Join-Path $output 'package'
New-Item -ItemType Directory -Force -Path $package | Out-Null
$state = Join-Path $output 'signing-result.json'
$cert = $null
if (Test-Path -LiteralPath $state) {
    $previous = Get-Content -LiteralPath $state -Raw | ConvertFrom-Json
    $cert = Get-Item -LiteralPath "Cert:/CurrentUser/My/$($previous.certificateThumbprint)" -ErrorAction SilentlyContinue
    if ($cert -and (-not $cert.HasPrivateKey -or $cert.NotAfter -lt (Get-Date).AddDays(7))) { $cert = $null }
}
if (-not $cert) {
    $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject 'CN=yap Virtual Mic Local Test' `
        -FriendlyName 'yap Virtual Mic local driver development' -CertStoreLocation Cert:/CurrentUser/My `
        -KeyAlgorithm RSA -KeyLength 3072 -HashAlgorithm SHA256 -KeyExportPolicy NonExportable `
        -NotAfter (Get-Date).AddYears(1)
}
$publicCert = Join-Path $output 'YapVirtualMic-Test.cer'
Export-Certificate -Cert $cert -FilePath $publicCert -Force | Out-Null

foreach ($name in 'YapVirtualMic.sys', 'YapVirtualMic.inf', 'LICENSE-MS-PL.txt') {
    Copy-Item -LiteralPath (Join-Path $build "package/$name") -Destination $package
}
$binary = Join-Path $package 'YapVirtualMic.sys'
$catalog = Join-Path $package 'YapVirtualMic.cat'
& $signtool sign /fd SHA256 /ph /s My /sha1 $cert.Thumbprint $binary
if ($LASTEXITCODE -ne 0) { throw 'Embedded kernel test signature failed.' }
& $inf2cat "/driver:$package" /os:10_CO_X64,10_NI_X64,10_GE_X64 /verbose 2>&1 | Tee-Object -FilePath (Join-Path $output 'inf2cat.log')
if ($LASTEXITCODE -ne 0) { throw 'Signed-binary catalog regeneration failed.' }
& $signtool sign /fd SHA256 /s My /sha1 $cert.Thumbprint $catalog
if ($LASTEXITCODE -ne 0) { throw 'Catalog test signature failed.' }

$artifacts = foreach ($file in $binary, (Join-Path $package 'YapVirtualMic.inf'), $catalog) {
    [ordered]@{ name = [IO.Path]::GetFileName($file); sha256 = (Get-FileHash -LiteralPath $file).Hash }
}
foreach ($file in $binary, $catalog) {
    $signature = Get-AuthenticodeSignature -LiteralPath $file
    if (-not $signature.SignerCertificate -or $signature.SignerCertificate.Thumbprint -ne $cert.Thumbprint -or
        $signature.Status -in 'NotSigned', 'HashMismatch', 'NotSupportedFileFormat', 'Incompatible') {
        throw "Test signature missing or invalid: $file ($($signature.Status))."
    }
}
[ordered]@{
    capturedUtc = [DateTime]::UtcNow.ToString('o')
    package = $package
    certificateThumbprint = $cert.Thumbprint
    certificateSubject = $cert.Subject
    certificateExpiresUtc = $cert.NotAfter.ToUniversalTime().ToString('o')
    certificateStore = 'CurrentUser/My; private key non-exportable'
    publicCertificate = $publicCert
    artifacts = $artifacts
    trust = 'No trust stores modified by this script; trust verification occurs at install'
    installed = $false
} | ConvertTo-Json -Depth 6 | Set-Content -Encoding UTF8 $state
Write-Host "Test-signed package: $package"
Write-Host "Public certificate: $publicCert"
