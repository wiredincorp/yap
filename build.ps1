<#
.SYNOPSIS
    Builds and tests all of yap: the Rust engine, then the .NET client and WinUI app.

.EXAMPLE
    ./build.ps1                 # debug build + all tests
    ./build.ps1 -Run            # ...then launch the app
    ./build.ps1 -Configuration Release -SkipTests
    ./build.ps1 -Configuration Release -Deny   # what CI runs: adds the cargo-deny policy check
#>
[CmdletBinding()]
param(
    [ValidateSet('Debug', 'Release')]
    [string]$Configuration = 'Debug',
    [switch]$SkipTests,
    [switch]$Run,
    # Also check dependency licenses, sources and advisories against deny.toml.
    # Needs cargo-deny (`cargo install cargo-deny --locked`) and network access.
    [switch]$Deny,
    [string]$OutputRoot
)

$ErrorActionPreference = 'Stop'
$repo = $PSScriptRoot

# rustup installs cargo here, but not every shell has it on PATH.
$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (-not (Get-Command cargo -ErrorAction SilentlyContinue) -and (Test-Path (Join-Path $cargoBin 'cargo.exe'))) {
    $env:PATH = "$cargoBin;$env:PATH"
}
foreach ($tool in 'cargo', 'dotnet') {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
        throw "'$tool' was not found. See 'Get started' in README.md."
    }
}

function Invoke-Step([string]$Name, [scriptblock]$Step) {
    Write-Host "`n== $Name ==" -ForegroundColor Cyan
    & $Step
    if ($LASTEXITCODE -ne 0) { throw "$Name failed (exit code $LASTEXITCODE)." }
}

$cargoProfile = @(if ($Configuration -eq 'Release') { '--release' })
# The tests skip link-time optimisation, which takes far longer than they do (see Cargo.toml).
$testProfile = @(if ($Configuration -eq 'Release') { '--profile', 'release-test' })
$solution = Join-Path $repo 'app\MicChain.sln'

Push-Location $repo
try {
    $managedOutput = @()
    if ($OutputRoot) {
        $OutputRoot = [IO.Path]::GetFullPath($OutputRoot).TrimEnd([IO.Path]::DirectorySeparatorChar) + [IO.Path]::DirectorySeparatorChar
        $managedOutput = @("-p:BaseOutputPath=$OutputRoot")
    }
    Invoke-Step 'Engine: build' { cargo build --workspace @cargoProfile }
    if (-not $SkipTests) {
        Invoke-Step 'Engine: format check' { cargo fmt --all -- --check }
        Invoke-Step 'Engine: clippy' { cargo clippy --workspace --all-targets @cargoProfile -- -D warnings }
        Invoke-Step 'Engine: tests' { cargo test --workspace @testProfile }
    }
    if ($Deny) {
        if (-not (Get-Command cargo-deny -ErrorAction SilentlyContinue)) {
            throw "-Deny needs cargo-deny. Install it with 'cargo install cargo-deny --locked'."
        }
        Invoke-Step 'Engine: dependency policy (cargo-deny)' { cargo deny check }
    }

    # The engine is already built above, so the .NET build only copies it.
    Invoke-Step 'App: build' { dotnet build $solution -c $Configuration -p:SkipEngineBuild=true @managedOutput --nologo -v:minimal }
    if (-not $SkipTests) {
        Invoke-Step 'App: tests' { dotnet test $solution -c $Configuration --no-build @managedOutput --nologo -v:minimal }
    }

    if ($Run) {
        $appFolder = if ($OutputRoot) { Join-Path $OutputRoot "x64/$Configuration" } else { Join-Path $repo "app/MicChain.App/bin/x64/$Configuration" }
        $app = Get-ChildItem $appFolder -Recurse -Filter yap.exe |
            Select-Object -First 1
        if (-not $app) { throw 'yap.exe was not found in the build output.' }
        Write-Host "`nStarting $($app.FullName)" -ForegroundColor Green
        Start-Process $app.FullName
    }
}
finally {
    Pop-Location
}
