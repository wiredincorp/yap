<#
.SYNOPSIS
    Builds and tests all of yap: the audio engine and the app, both Rust.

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
    [switch]$Deny
)

$ErrorActionPreference = 'Stop'
$repo = $PSScriptRoot

# rustup installs cargo here, but not every shell has it on PATH.
$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (-not (Get-Command cargo -ErrorAction SilentlyContinue) -and (Test-Path (Join-Path $cargoBin 'cargo.exe'))) {
    $env:PATH = "$cargoBin;$env:PATH"
}
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "'cargo' was not found. See 'Build from source' in README.md."
}

function Invoke-Step([string]$Name, [scriptblock]$Step) {
    Write-Host "`n== $Name ==" -ForegroundColor Cyan
    & $Step
    if ($LASTEXITCODE -ne 0) { throw "$Name failed (exit code $LASTEXITCODE)." }
}

$cargoProfile = @(if ($Configuration -eq 'Release') { '--release' })
# The tests skip link-time optimisation, which takes far longer than they do (see Cargo.toml).
$testProfile = @(if ($Configuration -eq 'Release') { '--profile', 'release-test' })

Push-Location $repo
try {
    Invoke-Step 'build' { cargo build --workspace @cargoProfile }
    if (-not $SkipTests) {
        Invoke-Step 'format check' { cargo fmt --all -- --check }
        Invoke-Step 'clippy' { cargo clippy --workspace --all-targets @cargoProfile -- -D warnings }
        Invoke-Step 'tests' { cargo test --workspace @testProfile }
    }
    if ($Deny) {
        if (-not (Get-Command cargo-deny -ErrorAction SilentlyContinue)) {
            throw "-Deny needs cargo-deny. Install it with 'cargo install cargo-deny --locked'."
        }
        Invoke-Step 'dependency policy (cargo-deny)' { cargo deny check }
    }

    if ($Run) {
        $app = Get-Item (Join-Path $repo "target/$(if ($Configuration -eq 'Release') { 'release' } else { 'debug' })/yap.exe")
        Write-Host "`nStarting $($app.FullName)" -ForegroundColor Green
        Start-Process $app.FullName
    }
}
finally {
    Pop-Location
}
