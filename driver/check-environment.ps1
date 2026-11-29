<#
.SYNOPSIS
Read-only inventory of the locally installed Windows driver build prerequisites.
.DESCRIPTION
Does not install tools or drivers, inspect certificates, change boot settings,
stop audio, or require administrator access. EWDK/NuGet toolchains are not probed.
#>
[CmdletBinding()]
param(
    [string]$KitsRoot,
    [switch]$AsJson,
    [switch]$RequireKernelTools
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if (-not $KitsRoot) {
    $kitsKey = Get-ItemProperty 'HKLM:/SOFTWARE/Microsoft/Windows Kits/Installed Roots' -ErrorAction SilentlyContinue
    if ($kitsKey -and $kitsKey.PSObject.Properties['KitsRoot10']) {
        $KitsRoot = $kitsKey.KitsRoot10
    } else {
        $KitsRoot = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10'
    }
}
$KitsRoot = [IO.Path]::GetFullPath($KitsRoot)

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$visualStudio = @()
if (Test-Path -LiteralPath $vswhere) {
    $installations = & $vswhere -all -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -format json
    if ($LASTEXITCODE -ne 0) { throw 'Visual Studio discovery failed.' }
    foreach ($installation in ($installations | ConvertFrom-Json)) {
        $installRoot = $installation.installationPath
        $toolsets = @(Get-ChildItem (Join-Path $installRoot 'MSBuild/Microsoft/VC') -Directory -ErrorAction SilentlyContinue |
            ForEach-Object {
                Join-Path $_.FullName 'Platforms/x64/PlatformToolsets/WindowsKernelModeDriver10.0/Toolset.props'
            } | Where-Object { Test-Path -LiteralPath $_ })
        $visualStudio += [pscustomobject]@{
            path = $installRoot
            version = $installation.installationVersion
            msbuild = Test-Path -LiteralPath (Join-Path $installRoot 'MSBuild/Current/Bin/MSBuild.exe')
            kernelToolsets = $toolsets
        }
    }
}

$kits = @()
foreach ($include in (Get-ChildItem (Join-Path $KitsRoot 'Include') -Directory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match '^10\.0\.\d+\.\d+$' } | Sort-Object Name)) {
    $version = $include.Name
    $checks = [ordered]@{
        sdkHeaders = Test-Path -LiteralPath (Join-Path $include.FullName 'um/Windows.h')
        sdkLibraries = Test-Path -LiteralPath (Join-Path $KitsRoot "Lib/$version/um/x64/kernel32.lib")
        kernelHeaders = Test-Path -LiteralPath (Join-Path $include.FullName 'km/ntddk.h')
        audioHeaders = Test-Path -LiteralPath (Join-Path $include.FullName 'km/portcls.h')
        kernelLibraries = Test-Path -LiteralPath (Join-Path $KitsRoot "Lib/$version/km/x64/ntoskrnl.lib")
        audioLibraries = Test-Path -LiteralPath (Join-Path $KitsRoot "Lib/$version/km/x64/portcls.lib")
        stampInf = Test-Path -LiteralPath (Join-Path $KitsRoot "bin/$version/x64/stampinf.exe")
        infVerif = (Test-Path -LiteralPath (Join-Path $KitsRoot "Tools/$version/x64/infverif.exe")) -or
            (Test-Path -LiteralPath (Join-Path $KitsRoot "bin/$version/x64/infverif.exe"))
        inf2Cat = (Test-Path -LiteralPath (Join-Path $KitsRoot "bin/$version/x64/Inf2Cat.exe")) -or
            (Test-Path -LiteralPath (Join-Path $KitsRoot "bin/$version/x86/Inf2Cat.exe"))
    }
    $missing = @($checks.GetEnumerator() | Where-Object { -not $_.Value } | ForEach-Object { $_.Key })
    $kits += [pscustomobject]@{ version = $version; checks = $checks; missing = $missing }
}

$hasKit = @($kits | Where-Object { $_.missing.Count -eq 0 }).Count -gt 0
$hasToolset = @($visualStudio | Where-Object { $_.msbuild -and $_.kernelToolsets.Count -gt 0 }).Count -gt 0
$found = $hasKit -and $hasToolset
$report = [pscustomobject][ordered]@{
    capturedUtc = [DateTime]::UtcNow.ToString('o')
    scope = 'Installed Windows Kits + Visual Studio x64; excludes EWDK and NuGet toolchains'
    kitsRoot = $KitsRoot
    visualStudio = $visualStudio
    kits = $kits
    kernelPrerequisitesFound = $found
    note = 'Inventory only; successful kernel compilation, signing and install have not been verified.'
}
if ($AsJson) {
    $report | ConvertTo-Json -Depth 8
} else {
    $report
}
if ($RequireKernelTools -and -not $found) {
    throw 'Kernel build prerequisites are incomplete. See the kit checks and Visual Studio kernelToolsets above.'
}
