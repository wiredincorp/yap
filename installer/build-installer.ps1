<#
.SYNOPSIS
    Builds the unsigned, per-user yap installer (dist\yap-setup-<version>-x64-unsigned.exe).

.DESCRIPTION
    1. Unless -SkipBuild: runs ../build.ps1 -Configuration Release (engine + app + tests).
    2. Copies yap.exe and yap-engine.exe to dist\stage, and Tune if asked.
    3. Compiles installer\yap.iss with Inno Setup's ISCC.exe.

    The installer does not install the kernel driver, bundle a vendor cable or
    sign anything. See docs/DISTRIBUTION.md.

.EXAMPLE
    ./installer/build-installer.ps1                  # build, test, stage, compile
    ./installer/build-installer.ps1 -SkipBuild       # reuse an existing Release build
    ./installer/build-installer.ps1 -StageOnly       # stop after staging (no Inno Setup needed)
    ./installer/build-installer.ps1 -IsccPath 'C:\tools\Inno Setup 7\ISCC.exe'
    ./installer/build-installer.ps1 -TuneFolder <folder with yap_tune.dll and its LICENSE>
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [switch]$SkipTests,
    [switch]$StageOnly,
    [string]$IsccPath,
    # Tune is a separate module with its own licence. yap works without it.
    [string]$TuneFolder
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$dist = Join-Path $repo 'dist'
$stage = Join-Path $dist 'stage'

function Find-Iscc {
    if ($IsccPath) {
        if (-not (Test-Path $IsccPath)) { throw "ISCC.exe not found at '$IsccPath'." }
        return (Resolve-Path $IsccPath).Path
    }
    $onPath = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($onPath) { return $onPath.Source }
    $candidates = foreach ($root in $env:LOCALAPPDATA, $env:ProgramFiles, ${env:ProgramFiles(x86)}) {
        if ($root) {
            Join-Path $root 'Programs\Inno Setup 7\ISCC.exe'
            Join-Path $root 'Inno Setup 7\ISCC.exe'
            Join-Path $root 'Programs\Inno Setup 6\ISCC.exe'
            Join-Path $root 'Inno Setup 6\ISCC.exe'
        }
    }
    $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
}

# One version for the whole product, kept in Cargo.toml.
$version = (Select-String -Path (Join-Path $repo 'Cargo.toml') -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches.Groups[1].Value
if (-not $version) { throw 'No version in Cargo.toml.' }
# Windows file versions are numbers only: 1.0.0-alpha.1 becomes 1.0.0.
$numericVersion = ($version -split '[-+]')[0]
if ($numericVersion -notmatch '^\d+(\.\d+){1,3}$') { throw "Version '$version' does not start with a numeric version." }

if (-not $SkipBuild) {
    $buildArgs = @{ Configuration = 'Release' }
    if ($SkipTests) { $buildArgs.SkipTests = $true }
    & (Join-Path $repo 'build.ps1') @buildArgs
}

Write-Host "`n== Installer: stage yap $version ==" -ForegroundColor Cyan
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Force $stage | Out-Null
foreach ($name in 'yap.exe', 'yap-engine.exe') {
    $built = Join-Path $repo "target\release\$name"
    if (-not (Test-Path $built)) { throw "$built not found. Run ./build.ps1 -Configuration Release first." }
    # Both must come from this version's build.
    $productVersion = (Get-Item $built).VersionInfo.ProductVersion
    if ($name -eq 'yap.exe' -and $productVersion -ne $version) { throw "$name is version '$productVersion', not $version. Rebuild it." }
    Copy-Item $built $stage
}
Write-Host "Staged yap.exe and yap-engine.exe into $stage"
if ($TuneFolder) {
    $licenses = New-Item -ItemType Directory -Force (Join-Path $stage 'licenses')
    Copy-Item (Join-Path $TuneFolder 'yap_tune.dll') $stage
    Copy-Item (Join-Path $TuneFolder 'LICENSE') (Join-Path $licenses 'LICENSE-TUNE')
    Write-Host 'Staged Tune.'
}
else { Write-Host 'Without Tune: no -TuneFolder given.' }

if ($StageOnly) { return }

$iscc = Find-Iscc
if (-not $iscc) {
    throw @"
Inno Setup's ISCC.exe was not found. Inno Setup 6.3+ or 7 is needed; a per-user
install needs no admin rights. Either install it interactively:

    winget install --id JRSoftware.InnoSetup.7 -e -s winget -i     (if asked, choose "Install for me only")

or pass -IsccPath <path to ISCC.exe>. The staged files are in $stage.
"@
}

Write-Host "`n== Installer: compile with $iscc ==" -ForegroundColor Cyan
& $iscc /Q "/DAppVersion=$version" "/DAppNumericVersion=$numericVersion" "/DStageDir=$stage" "/DRepoRoot=$repo" "/DOutputDir=$dist" (Join-Path $PSScriptRoot 'yap.iss')
if ($LASTEXITCODE -ne 0) { throw "ISCC failed (exit code $LASTEXITCODE)." }
$setup = Join-Path $dist "yap-setup-$version-x64-unsigned.exe"
Write-Host "`nBuilt $setup (unsigned)" -ForegroundColor Green
