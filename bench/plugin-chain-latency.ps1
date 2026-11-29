<#
.SYNOPSIS
M4: reported latency and processing time of live VST3 nodes, alone and as a chain.

.DESCRIPTION
Runs engine/micchain-engine/tests/plugin_chain_latency.rs (Release) against the
locally built vst3-rs gain fixture and the installed plugins the docs already
use (RC-20 Retro Color, Fresh Air, soothe2). Missing plugins are skipped and
listed. No audio device is opened. The result adds machine and build metadata.

Reported latency is what each plugin returns from getLatencySamples after
processing is set up. It is not a measured acoustic or round-trip latency.

.EXAMPLE
./bench/plugin-chain-latency.ps1 -OutputPath bench/results/2026-11-17-yap-plugin-chain-latency.json
#>
[CmdletBinding()]
param(
    [string]$OutputPath,
    [ValidateRange(100, 1000000)][int]$Blocks = 2000,
    [string]$Configs = '48000:128,48000:480,192000:1024',
    [string]$FixturePath
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { $env:PATH = "$cargoBin;$env:PATH" }

if (-not $FixturePath) {
    $FixturePath = Join-Path $repo 'bench/tmp/vst3-fixture/release/examples/gain.dll'
    if (-not (Test-Path $FixturePath)) {
        # Same unmodified example tools/verify-vst3-fixture.ps1 builds.
        $metadata = cargo metadata --manifest-path (Join-Path $repo 'Cargo.toml') --format-version 1 --locked | ConvertFrom-Json
        $binding = $metadata.packages | Where-Object { $_.name -eq 'vst3' -and $_.version -eq '0.3.0' } | Select-Object -First 1
        if (-not $binding) { throw 'Expected the pinned vst3 0.3.0 dependency' }
        cargo build --manifest-path $binding.manifest_path --example gain --release --target-dir (Join-Path $repo 'bench/tmp/vst3-fixture')
        if ($LASTEXITCODE -ne 0) { throw 'Gain fixture build failed' }
    }
}
$vst3 = 'C:/Program Files/Common Files/VST3'
$candidates = @(
    [pscustomobject]@{ Label = 'gain fixture'; Path = [IO.Path]::GetFullPath($FixturePath); Class = '5222336E2254004AAA69301AF318797D' }
    [pscustomobject]@{ Label = 'RC-20 Retro Color'; Path = "$vst3/RC-20 Retro Color.vst3"; Class = '01EFCDAB8291EBFA786C6E4178615243' }
    [pscustomobject]@{ Label = 'Fresh Air'; Path = "$vst3/Slate Digital/Fresh Air.vst3"; Class = 'F2A24CCD9800AC4900439BB9001CB96A' }
    [pscustomobject]@{ Label = 'soothe2'; Path = "$vst3/oeksound/soothe2_x64.vst3"; Class = '01EFCDAB8291EBFA4F656B5353746842' }
)
$present = @($candidates | Where-Object { Test-Path -LiteralPath $_.Path })
$missing = @($candidates | Where-Object { -not (Test-Path -LiteralPath $_.Path) } | ForEach-Object { $_.Label })
if (-not $present) { throw 'No plugins found' }

function Get-PluginBinary([string]$Path) {
    $item = Get-Item -LiteralPath $Path
    if (-not $item.PSIsContainer) { return $item }
    Get-ChildItem -LiteralPath (Join-Path $Path 'Contents/x86_64-win') -Filter *.vst3 | Select-Object -First 1
}
$pluginInfo = foreach ($p in $present) {
    $binary = Get-PluginBinary $p.Path
    [ordered]@{
        label = $p.Label; path = $p.Path; classId = $p.Class
        binary = $binary.FullName
        fileVersion = $binary.VersionInfo.FileVersion
        productVersion = $binary.VersionInfo.ProductVersion
        sha256 = (Get-FileHash -LiteralPath $binary.FullName -Algorithm SHA256).Hash
    }
}

if (-not $OutputPath) { $OutputPath = Join-Path $PSScriptRoot "tmp/plugin-chain-latency-$(Get-Date -Format 'yyyyMMdd-HHmmss').json" }
$destination = [IO.Path]::GetFullPath($OutputPath)
New-Item -ItemType Directory -Force (Split-Path $destination -Parent) | Out-Null
$raw = Join-Path ([IO.Path]::GetTempPath()) "yap-plugin-chain-$PID.json"

$env:YAP_BENCH_PLUGINS = ($present | ForEach-Object { "$($_.Label)|$($_.Path)|$($_.Class)" }) -join ';'
$env:YAP_BENCH_OUT = $raw
$env:YAP_BENCH_BLOCKS = "$Blocks"
$env:YAP_BENCH_CONFIGS = $Configs
$started = [DateTime]::UtcNow.ToString('o')
Push-Location $repo
try {
    cargo test --release -p micchain-engine --test plugin_chain_latency -- --nocapture --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw "Benchmark failed (exit $LASTEXITCODE)" }
} finally {
    Pop-Location
    Remove-Item Env:YAP_BENCH_PLUGINS, Env:YAP_BENCH_OUT, Env:YAP_BENCH_BLOCKS, Env:YAP_BENCH_CONFIGS -ErrorAction SilentlyContinue
}
$report = Get-Content -LiteralPath $raw -Raw | ConvertFrom-Json
Remove-Item -LiteralPath $raw

$os = Get-CimInstance Win32_OperatingSystem
[ordered]@{
    startedUtc = $started
    gitHead = (git -C $repo rev-parse HEAD)
    dirty = [bool](git -C $repo status --porcelain)
    configuration = 'Release'
    rustc = (rustc --version)
    windows = "$($os.Caption) $($os.Version) build $($os.BuildNumber)"
    cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1 -ExpandProperty Name)
    logicalProcessors = [Environment]::ProcessorCount
    powerPlan = (powercfg /getactivescheme) -join ' '
    plugins = @($pluginInfo)
    skippedMissing = $missing
    report = $report
    measured = 'Per plugin: latency from getLatencySamples after setupProcessing/setActive at each rate, and wall-clock time per process() call on an MMCSS Pro Audio thread with a synthetic tone. Chain: the same nodes in sequence; latency is the sum of reported values.'
    notMeasured = 'No microphone, endpoint or physical loopback; no acoustic/round-trip latency; no latency compensation; no editor windows open; plugin CPU depends on its settings (defaults here).'
} | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath $destination
Write-Host "Saved $destination"
if ($missing) { Write-Host "Skipped (not installed): $($missing -join ', ')" }
