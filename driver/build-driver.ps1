<#
.SYNOPSIS
Builds the x64 WaveRT driver, verifies its INF, and creates an unsigned catalog.
.DESCRIPTION
Does not create/trust certificates, enable test signing, install/load the driver,
change Windows audio defaults, or reboot. Package output is under bench/tmp.
#>
[CmdletBinding()]
param(
    [ValidateSet('Debug', 'Release')]
    [string]$Configuration = 'Release',
    [switch]$Analyze
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$inventory = & (Join-Path $PSScriptRoot 'check-environment.ps1') -AsJson -RequireKernelTools | ConvertFrom-Json
$kit = @($inventory.kits | Where-Object { $_.version -eq '10.0.26100.0' -and $_.missing.Count -eq 0 })
if ($kit.Count -eq 0) { throw 'This project requires SDK/WDK build 26100 and its INF tools.' }
$vs = $inventory.visualStudio | Where-Object { $_.msbuild -and $_.kernelToolsets.Count -gt 0 } | Select-Object -First 1
$msbuild = Join-Path $vs.path 'MSBuild/Current/Bin/MSBuild.exe'
$build = Join-Path $repo "bench/tmp/driver-kernel/$Configuration"
New-Item -ItemType Directory -Force -Path $build | Out-Null
$analysisArgs = @()
if ($Analyze) { $analysisArgs = @('/p:RunCodeAnalysis=true') }
$log = Join-Path $build 'build.log'
& $msbuild (Join-Path $PSScriptRoot 'kernel/YapVirtualMic.vcxproj') "/p:Configuration=$Configuration" /p:Platform=x64 /nologo /v:minimal /fl "/flp:logfile=$log;verbosity=normal" @analysisArgs
if ($LASTEXITCODE -ne 0) { throw "Driver build failed. See $log" }
$analysisFindings = $null
if ($Analyze) {
    $analysisLog = Join-Path $build 'obj/vc.nativecodeanalysis.all.xml'
    if (-not (Test-Path -LiteralPath $analysisLog)) { throw 'WDK code analysis did not produce its diagnostic report.' }
    [xml]$analysis = Get-Content -LiteralPath $analysisLog -Raw
    $analysisFindings = $analysis.SelectNodes('//DEFECT').Count
    if ($analysisFindings -gt 0) { throw "WDK code analysis reported $analysisFindings finding(s). See $analysisLog" }
}

$package = Join-Path $build 'package'
New-Item -ItemType Directory -Force -Path $package | Out-Null
Copy-Item -LiteralPath (Join-Path $build 'YapVirtualMic.sys') -Destination $package
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'kernel/YapVirtualMic.inx') -Destination (Join-Path $package 'YapVirtualMic.inf')
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'kernel/LICENSE-MS-PL.txt') -Destination $package
$verifier = Join-Path $inventory.kitsRoot 'Tools/10.0.26100.0/x64/infverif.exe'
if (-not (Test-Path -LiteralPath $verifier)) {
    $verifier = Join-Path $inventory.kitsRoot 'bin/10.0.26100.0/x64/infverif.exe'
}
$infLog = Join-Path $build 'infverif.log'
& $verifier /w /v (Join-Path $package 'YapVirtualMic.inf') 2>&1 | Tee-Object -FilePath $infLog
if ($LASTEXITCODE -ne 0) { throw "INF verification failed. See $infLog" }
$inf2cat = Join-Path $inventory.kitsRoot 'bin/10.0.26100.0/x86/Inf2Cat.exe'
if (-not (Test-Path -LiteralPath $inf2cat)) {
    $inf2cat = Join-Path $inventory.kitsRoot 'bin/10.0.26100.0/x64/Inf2Cat.exe'
}
$catLog = Join-Path $build 'inf2cat.log'
& $inf2cat "/driver:$package" /os:10_CO_X64,10_NI_X64,10_GE_X64 /verbose 2>&1 | Tee-Object -FilePath $catLog
if ($LASTEXITCODE -ne 0) { throw "Catalog generation failed. See $catLog" }

$artifacts = @('YapVirtualMic.sys', 'YapVirtualMic.inf', 'YapVirtualMic.cat') | ForEach-Object {
    $path = Join-Path $package $_
    if (-not (Test-Path -LiteralPath $path)) { throw "Missing package artifact: $path" }
    [pscustomobject]@{ name = $_; sha256 = (Get-FileHash -LiteralPath $path).Hash }
}
[ordered]@{
    capturedUtc = [DateTime]::UtcNow.ToString('o')
    configuration = $Configuration
    codeAnalysisRequested = [bool]$Analyze
    codeAnalysisFindings = $analysisFindings
    package = $package
    artifacts = $artifacts
    signing = 'Unsigned development package; not installed or load-tested'
    kernelPrerequisites = $inventory
} | ConvertTo-Json -Depth 10 | Set-Content -Encoding UTF8 (Join-Path $build 'build-result.json')
Write-Host "Unsigned driver package: $package"
