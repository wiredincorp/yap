<#
.SYNOPSIS
Builds the pinned vst3-rs gain example locally and verifies real parameter audio.
The example is MIT OR Apache-2.0. No third-party plugin binary is committed.
#>
[CmdletBinding()]
param([string]$EnginePath='target/release/yap-engine.exe')
$ErrorActionPreference='Stop'
$repo=[IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$cargoBin=Join-Path $env:USERPROFILE '.cargo/bin'
if(-not(Get-Command cargo -ErrorAction SilentlyContinue)){$env:PATH="$cargoBin;$env:PATH"}
$metadata=cargo metadata --manifest-path (Join-Path $repo 'Cargo.toml') --format-version 1 --locked | ConvertFrom-Json
if($LASTEXITCODE-ne0){throw 'cargo metadata failed'}
$binding=$metadata.packages | Where-Object {$_.name-eq'vst3' -and $_.version-eq'0.3.0'} | Select-Object -First 1
if(-not $binding){throw 'Expected pinned vst3 0.3.0 dependency'}
$target=Join-Path $repo 'bench/tmp/vst3-fixture'
cargo build --manifest-path $binding.manifest_path --example gain --release --target-dir $target
if($LASTEXITCODE-ne0){throw 'Gain fixture build failed'}
$fixture=Join-Path $target 'release/examples/gain.dll'
$unity=Join-Path $repo 'bench/tmp/vst3-fixture-unity.json'
$quarter=Join-Path $repo 'bench/tmp/vst3-fixture-quarter.json'
& (Join-Path $PSScriptRoot 'verify-vst3-processing.ps1') -EnginePath $EnginePath -PluginPaths $fixture -ResultsPath $unity
if($LASTEXITCODE-ne0){throw 'Default fixture processing failed'}
& (Join-Path $PSScriptRoot 'verify-vst3-processing.ps1') -EnginePath $EnginePath -PluginPaths $fixture -Parameter '0=0.25' -ResultsPath $quarter
if($LASTEXITCODE-ne0){throw 'Parameter fixture processing failed'}
$a=(Get-Content $unity -Raw|ConvertFrom-Json).plugins[0].report
$b=(Get-Content $quarter -Raw|ConvertFrom-Json).plugins[0].report
if([Math]::Abs($a.outputRms/$a.inputRms-1)-gt1e-6){throw 'Unity gain fixture changed the signal'}
if([Math]::Abs($b.outputRms/$b.inputRms-0.25)-gt1e-6){throw 'Normalized gain point did not produce quarter-amplitude audio'}
@{capturedUtc=[DateTime]::UtcNow.ToString('o');fixture='Unmodified vst3-rs 0.3.0 examples/gain.rs built locally';fixtureSha256=(Get-FileHash $fixture).Hash;engineSha256=(Get-FileHash $EnginePath).Hash;unity=$a;quarterGain=$b;status='Actual plugin component processing and SDK parameter queue changed output RMS as expected'} | ConvertTo-Json -Depth 8 | Set-Content (Join-Path $repo 'bench/results/2026-11-16-yap-vst3-fixture.json')
'VST3 UNITY AND PARAMETER AUDIO CHECKS PASSED'
