<#
.SYNOPSIS
    Builds and tests all of yap: the audio engine and the app, both Rust.

.DESCRIPTION
    -Fast is for trying a change: an optimised app without link-time
    optimisation, and no checks. -Check is for before a commit: format, lint and
    tests. Neither is what ships; that is -Configuration Release.

    All worktrees of a clone share one folder of compiled dependencies
    (target/shared in the main checkout), so a new worktree starts warm. Builds
    through this script wait for each other. Plain cargo commands do not use the
    shared folder.

.EXAMPLE
    ./build.ps1 -Fast -Run      # try a change
    ./build.ps1 -Check          # format, lint and tests, without the shipping build
    ./build.ps1                 # debug build + all tests
    ./build.ps1 -Configuration Release -SkipTests
    ./build.ps1 -Configuration Release -Deny   # what CI covers: adds the cargo-deny policy check
#>
[CmdletBinding()]
param(
    [ValidateSet('Debug', 'Release')]
    [string]$Configuration = 'Debug',
    [switch]$Fast,
    [switch]$Check,
    [switch]$SkipTests,
    [switch]$Run,
    # Also check dependency licenses, sources and advisories against deny.toml.
    # Needs cargo-deny (`cargo install cargo-deny --locked`) and network access.
    [switch]$Deny,
    # How many compilers run at once. Default: CARGO_BUILD_JOBS, or one per CPU thread.
    [ValidateRange(0, 256)][int]$Jobs = 0,
    # Saves cargo's report of what took how long (cargo-timings in the target folder).
    [switch]$Timings
)

$ErrorActionPreference = 'Stop'
$repo = $PSScriptRoot
if ($Fast -and $Check) { throw 'Use -Fast to try a change or -Check to check it, not both.' }
if ($Check -and $SkipTests) { throw '-Check runs the tests; leave out -SkipTests.' }
if ($Check -and $Run) { throw '-Check builds no app to start. Use -Fast -Run.' }

# rustup installs cargo here, but not every shell has it on PATH.
$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (-not (Get-Command cargo -ErrorAction SilentlyContinue) -and (Test-Path (Join-Path $cargoBin 'cargo.exe'))) {
    $env:PATH = "$cargoBin;$env:PATH"
}
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "'cargo' was not found. See 'Build from source' in README.md."
}

$times = [ordered]@{}
function Invoke-Step([string]$Name, [scriptblock]$Step) {
    Write-Host "`n== $Name ==" -ForegroundColor Cyan
    $clock = [Diagnostics.Stopwatch]::StartNew()
    & $Step
    $times[$Name] = $clock.Elapsed
    if ($LASTEXITCODE -ne 0) { throw "$Name failed (exit code $LASTEXITCODE)." }
}

# Cargo tells our crates in two worktrees apart only by file times. In a shared
# folder it can therefore call another worktree's code up to date and hand out
# its yap.exe. So when the worktree changes, our crates are cleaned first; the
# dependencies, nearly all of the time, stay.
function Use-SharedBuild {
    $common = git -C $repo rev-parse --path-format=absolute --git-common-dir 2>$null
    if ($LASTEXITCODE -ne 0 -or -not $common) { return }
    $shared = Join-Path (Split-Path $common -Parent) 'target\shared'
    New-Item -ItemType Directory -Force $shared | Out-Null
    $env:CARGO_BUILD_BUILD_DIR = $shared
    $stamp = Join-Path $shared 'worktree.txt'
    $last = if (Test-Path $stamp) { (Get-Content $stamp -Raw).Trim() }
    if ($last -eq $repo) { return }
    # No stamp while cleaning: stopped halfway, the next build cleans again.
    Remove-Item $stamp -ErrorAction SilentlyContinue
    # What each worktree compiles itself. Everything else is a dependency.
    $members = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).packages.name
    if (-not $members) { throw 'cargo did not list the packages of this worktree.' }
    $packages = $members | ForEach-Object { '-p'; $_ }
    foreach ($name in 'dev', 'release', 'release-test') {
        # An empty target folder keeps cargo off this worktree's finished yap.exe,
        # which may be running.
        cargo clean --quiet --profile $name --target-dir (Join-Path $shared 'none') @packages
        if ($LASTEXITCODE -ne 0) {
            throw "Could not clear the last worktree's build ($last). Is a yap built there still running?"
        }
    }
    Set-Content $stamp $repo
}

# Cargo hard-links the built files, and Windows does not replace a file that
# runs under any of its names. As copies, a running yap holds up only its own worktree.
function Copy-BuiltFiles([string]$Folder) {
    foreach ($name in 'yap.exe', 'yap-engine.exe', 'yap-mcp.exe', 'yap_crash_fixture.dll') {
        $file = Join-Path $Folder $name
        if (-not (Test-Path $file)) { continue }
        Copy-Item $file "$file.new"
        Move-Item "$file.new" $file -Force
    }
}

# -Fast and the tests share a profile, and so the dependencies: optimised and
# without debug assertions, like `release`, but without link-time optimisation.
$optimised = $Fast -or $Check -or $Configuration -eq 'Release'
$checkProfile = @(if ($optimised) { '--profile', 'release-test' })
$buildProfile = @(if ($Fast) { '--profile', 'release-test' } elseif ($optimised) { '--release' })
$output = if ($Fast) { 'release-test' } elseif ($optimised) { 'release' } else { 'debug' }
$timing = @(if ($Timings) { '--timings' })

$jobsBefore = $env:CARGO_BUILD_JOBS
$sharedBefore = $env:CARGO_BUILD_BUILD_DIR
if ($Jobs) { $env:CARGO_BUILD_JOBS = $Jobs }
$turn = [Threading.Mutex]::new($false, 'Local\yap-build')
$mine = $false
Push-Location $repo
try {
    try {
        $mine = $turn.WaitOne(0)
        if (-not $mine) {
            Write-Host 'Waiting for another yap build to finish...'
            $mine = $turn.WaitOne()
        }
    }
    # The build before was stopped. Its turn is ours.
    catch [Threading.AbandonedMutexException] { $mine = $true }
    # CI starts from its own cache of target/.
    if (-not $env:CI) { Use-SharedBuild }

    if (-not $Check) {
        Invoke-Step 'build' { cargo build --workspace @buildProfile @timing }
        Copy-BuiltFiles (Join-Path $repo "target/$output")
    }
    if (-not $Fast -and -not $SkipTests) {
        Invoke-Step 'format check' { cargo fmt --all -- --check }
        Invoke-Step 'clippy' { cargo clippy --workspace --all-targets @checkProfile @timing -- -D warnings }
        Invoke-Step 'tests' { cargo test --workspace @checkProfile @timing }
    }
    if ($Deny) {
        if (-not (Get-Command cargo-deny -ErrorAction SilentlyContinue)) {
            throw "-Deny needs cargo-deny. Install it with 'cargo install cargo-deny --locked'."
        }
        Invoke-Step 'dependency policy (cargo-deny)' { cargo deny check }
    }
}
finally {
    if ($mine) { $turn.ReleaseMutex() }
    $turn.Dispose()
    $env:CARGO_BUILD_JOBS = $jobsBefore
    $env:CARGO_BUILD_BUILD_DIR = $sharedBefore
    Pop-Location
    if ($times.Count) {
        Write-Host "`n== times =="
        $times.GetEnumerator() | ForEach-Object { Write-Host ('{0,-32} {1:mm\:ss}' -f $_.Key, $_.Value) }
    }
}

if ($Run) {
    $app = Get-Item (Join-Path $repo "target/$output/yap.exe")
    Write-Host "`nStarting $($app.FullName)" -ForegroundColor Green
    Start-Process $app.FullName
}
