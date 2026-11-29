<#
.SYNOPSIS
    Builds the unsigned, per-user yap installer (dist\yap-setup-<version>-x64-unsigned.exe).

.DESCRIPTION
    1. Unless -SkipBuild: runs ../build.ps1 -Configuration Release (engine + app + tests).
    2. Copies the Release app output (engine binary included, no .pdb) to dist\stage.
    3. Compiles installer\yap.iss with Inno Setup's ISCC.exe.

    The installer does not install the kernel driver, bundle a vendor cable or
    sign anything. See docs/DISTRIBUTION.md.

.EXAMPLE
    ./installer/build-installer.ps1                  # build, test, stage, compile
    ./installer/build-installer.ps1 -SkipBuild       # reuse an existing Release build
    ./installer/build-installer.ps1 -StageOnly       # stop after staging (no Inno Setup needed)
    ./installer/build-installer.ps1 -IsccPath 'C:\tools\Inno Setup 7\ISCC.exe'
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [switch]$SkipTests,
    [switch]$StageOnly,
    [string]$IsccPath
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

# One version for the whole product, kept in app/Directory.Build.props.
[xml]$props = Get-Content (Join-Path $repo 'app\Directory.Build.props')
$version = ($props.Project.PropertyGroup | ForEach-Object { $_.Version } | Where-Object { $_ } | Select-Object -First 1)
if (-not $version) { throw 'No <Version> in app/Directory.Build.props.' }
# Windows file versions are numbers only: 1.0.0-alpha.1 becomes 1.0.0.
$numericVersion = ($version -split '[-+]')[0]
if ($numericVersion -notmatch '^\d+(\.\d+){1,3}$') { throw "Version '$version' does not start with a numeric version." }

if (-not $SkipBuild) {
    $buildArgs = @{ Configuration = 'Release' }
    if ($SkipTests) { $buildArgs.SkipTests = $true }
    & (Join-Path $repo 'build.ps1') @buildArgs
}

$engine = Join-Path $repo 'target\release\yap-engine.exe'
if (-not (Test-Path $engine)) {
    throw "Release engine not found at $engine. Run ./build.ps1 -Configuration Release first."
}

Write-Host "`n== Installer: stage yap $version ==" -ForegroundColor Cyan
# Stage the Release build output itself: the folder build.ps1 -Run launches.
# (`dotnet publish` of this unpackaged WinUI app drops yap.pri and the .xbf
# files, without which the XAML does not load.) Framework-dependent, as built.
$app = Get-ChildItem (Join-Path $repo 'app\MicChain.App\bin\x64\Release') -Recurse -Filter yap.exe -ErrorAction SilentlyContinue |
    Select-Object -First 1
if (-not $app) { throw 'No Release yap.exe. Run ./build.ps1 -Configuration Release first.' }
$built = $app.DirectoryName
if ((Get-Item $engine).LastWriteTime -gt (Get-Item (Join-Path $built 'yap-engine.exe')).LastWriteTime) {
    throw "The app output's engine copy is older than $engine. Rebuild with ./build.ps1 -Configuration Release."
}
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Force $dist | Out-Null
Copy-Item $built $stage -Recurse
# Debug symbols stay out of the installer.
Get-ChildItem $stage -Recurse -Filter *.pdb | Remove-Item -Force
# An output folder built before the 1.0 rename can still hold the old executables.
foreach ($legacy in 'MicChain.exe', 'MicChain.dll', 'MicChain.pri', 'MicChain.deps.json', 'MicChain.runtimeconfig.json', 'micchain-engine.exe') {
    Remove-Item (Join-Path $stage $legacy) -Force -ErrorAction SilentlyContinue
}
foreach ($required in 'yap.exe', 'yap.pri', 'yap-engine.exe') {
    if (-not (Test-Path (Join-Path $stage $required))) { throw "$required is missing from $stage." }
}
Write-Host "Staged $((Get-ChildItem $stage -Recurse -File).Count) files from $built into $stage"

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
