<#
.SYNOPSIS
Measures the delay a yap engine build adds between a microphone and an output,
from the outside, with device timestamps.

.DESCRIPTION
Starts the given engine on a private pipe with private settings, then runs
engine/micchain-core/examples/latency_probe.rs, which records the microphone
and the output at the same time and cross-correlates them. The signal is
whatever the microphone picks up (its noise floor is enough), boosted by
-BoostDb in the chain. Boost stages add no delay.

Two routes:
  Cable    Output is a virtual cable. The probe records the cable's recording
           endpoint: the same stream Discord or OBS would read.
  Monitor  Output is a playback device. The probe taps the device's Windows
           mix (loopback). The output gain is -60 dB, so it cannot be heard or
           feed back. Other audio playing on that device can hide the signal;
           check correlationMedian.

Safety: audio starts muted and is unmuted only while the probe is watching. The
run refuses to start, or stops, if another app has the cable's recording
endpoint open. Nothing recorded is written to disk.

The device converters and USB, and the receiving app's own buffering, are not
included.

.PARAMETER Chain
Path to a settings.json (or a JSON chain) whose effects, including plugin
state, are used. Without it the chain holds only the boost.

.PARAMETER Extra
Extra audio settings as JSON, merged last, for options only some builds have.

.EXAMPLE
./bench/latency.ps1 -Engine target/release/yap-engine.exe -Capture $mic -Render $cable -Listen $cableMic
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Engine,
    [Parameter(Mandatory)][string]$Capture,
    [Parameter(Mandatory)][string]$Render,
    # The cable's recording endpoint. Leave out to tap -Render with loopback.
    [string]$Listen,
    [string]$Chain,
    [ValidateRange(0, 96)][double]$BoostDb = 48,
    [ValidateRange(4, 600)][int]$Seconds = 12,
    [string]$Extra,
    # How far before the reference the match may be, in ms (the probe's default is 20).
    [double]$BeforeMs = 20,
    # Reference to time the output against instead of -Capture's Windows
    # endpoint, e.g. 'asio:Focusrite USB ASIO:1' for input 1 of that driver. Some
    # interfaces' Windows timestamps are unreliable while their ASIO driver runs.
    [string]$Reference,
    # Seconds to run before measuring. The delay the engine chooses settles
    # over the first minute or two.
    [ValidateRange(0, 1800)][int]$SettleSeconds = 1,
    [string]$OutputPath
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$Engine = (Resolve-Path $Engine).Path
$probe = Join-Path $repo 'target/release/examples/latency_probe.exe'
if (-not (Test-Path $probe)) {
    $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { $env:PATH = "$cargoBin;$env:PATH" }
    cargo build --release -p micchain-core --example latency_probe
    if ($LASTEXITCODE -ne 0) { throw 'The probe did not build' }
}

function Assert-NobodyListening {
    if (-not $Listen) { return }
    # The engine itself records the cable when it measures the cable's delay.
    $own = if ($process) { $process.Id } else { -1 }
    $active = @(& $probe sessions $Listen | ConvertFrom-Json | Where-Object { $_.active -and $_.pid -ne $own })
    if ($active) { throw "Another app has the cable's recording endpoint open (process $($active.pid -join ', ')). Not starting." }
}
Assert-NobodyListening

$effects = @()
for ($left = $BoostDb; $left -gt 0; $left -= 24) { $effects += @{ kind = 'gain'; enabled = $true; gainDb = [Math]::Min(24, $left) } }
if ($Chain) {
    $loaded = Get-Content -Raw $Chain | ConvertFrom-Json
    $source = if ($loaded.audio) { $loaded.audio.chain } elseif ($loaded.chain) { $loaded.chain } else { $loaded }
    $effects += @($source.effects)
}
$work = Join-Path ([IO.Path]::GetTempPath()) "yap-latency-$PID"
New-Item -ItemType Directory -Force $work | Out-Null
$audio = [ordered]@{
    muted = $true; lowLatency = $true
    gainDb = $(if ($Listen) { 0 } else { -60 })
    captureDeviceId = $Capture; renderDeviceId = $Render
    monitorEnabled = $false
}
if ($Extra) { ($Extra | ConvertFrom-Json).PSObject.Properties | ForEach-Object { $audio[$_.Name] = $_.Value } }

$pipeName = "MicChain.Latency.$PID"
$process = $null; $pipe = $null; $meterMap = $null; $meterView = $null
$script:nextId = 0
function Invoke-Engine([string]$Method, $Params = @{}) {
    $id = ++$script:nextId
    $script:writer.WriteLine((@{ id = $id; method = $Method; params = $Params } | ConvertTo-Json -Depth 12 -Compress))
    while ($null -ne ($line = $script:reader.ReadLine())) {
        $message = $line | ConvertFrom-Json
        if ($message.id -eq $id) {
            if ($message.error) { throw "$Method failed: $($message.error.message)" }
            return $message.result
        }
    }
    throw "$Method got no reply: the engine closed the pipe"
}
try {
    $process = Start-Process $Engine -ArgumentList '--pipe', "\\.\pipe\$pipeName", '--ephemeral' -WindowStyle Hidden -PassThru
    $pipe = [IO.Pipes.NamedPipeClientStream]::new('.', $pipeName, 'InOut', 'Asynchronous')
    $pipe.Connect(20000)
    $utf8 = [Text.UTF8Encoding]::new($false)
    $script:reader = [IO.StreamReader]::new($pipe, $utf8)
    $script:writer = [IO.StreamWriter]::new($pipe, $utf8)
    $script:writer.AutoFlush = $true
    # An ephemeral engine starts muted and stopped, with nothing saved.
    Invoke-Engine 'audio.configure' $audio | Out-Null
    Invoke-Engine 'chain.set' @{ bypassed = $false; effects = @($effects) } | Out-Null
    Invoke-Engine 'audio.start' | Out-Null
    $deadline = (Get-Date).AddSeconds(60)
    do {
        Start-Sleep -Milliseconds 250
        $state = Invoke-Engine 'audio.getState'
        if ((Get-Date) -gt $deadline) { throw "Audio did not start: $($state.error)" }
    } until ($state.status -eq 'running')
    $problems = @($state.plugins | Where-Object { -not $_.loaded } | ForEach-Object { $_.error })
    if ($problems) { throw "A plugin did not load: $($problems -join '; ')" }
    # The engine's own delay figure, from the meter block the app reads.
    $descriptor = Invoke-Engine 'meters.open'
    $meterMap = [IO.MemoryMappedFiles.MemoryMappedFile]::OpenExisting($descriptor.name, 'Read')
    $meterView = $meterMap.CreateViewAccessor(0, 112, 'Read')
    function Read-Meters {
        [pscustomobject]@{
            latencyMs = [BitConverter]::ToSingle([BitConverter]::GetBytes([uint32]($meterView.ReadUInt64(88) -band 0xffffffff)), 0)
            underruns = $meterView.ReadUInt64(48)
        }
    }
    Start-Sleep -Seconds $SettleSeconds
    $settled = Read-Meters

    Assert-NobodyListening
    $arguments = @('measure', '--reference', $(if ($Reference) { '"' + $Reference + '"' } else { $Capture }), '--seconds', $Seconds, '--before-ms', $BeforeMs)
    $arguments += if ($Listen) { '--output', $Listen, '--allow-pid', $process.Id } else { '--output', $Render, '--loopback' }
    $out = Join-Path $work 'probe.json'; $errors = Join-Path $work 'probe.err'
    $measuring = Start-Process $probe -ArgumentList $arguments -NoNewWindow -PassThru -RedirectStandardOutput $out -RedirectStandardError $errors
    $null = $measuring.Handle # keeps ExitCode readable after it exits
    Start-Sleep -Milliseconds 300
    if (-not $measuring.HasExited) { Invoke-Engine 'audio.configure' @{ muted = $false } | Out-Null }
    $reported = [Collections.Generic.List[double]]::new()
    while (-not $measuring.WaitForExit(250)) { $reported.Add((Read-Meters).latencyMs) }
    $after = Read-Meters
    Invoke-Engine 'audio.configure' @{ muted = $true } | Out-Null
    if ($measuring.ExitCode -ne 0) { throw "The probe stopped: $(Get-Content -Raw $errors)" }

    $result = [ordered]@{
        engine = $Engine
        engineSha256 = (Get-FileHash -LiteralPath $Engine).Hash
        measuredUtc = [DateTime]::UtcNow.ToString('o')
        route = $(if ($Listen) { 'cable' } else { 'monitor' })
        plugins = @($state.settings.chain.effects | Where-Object plugin | ForEach-Object { $_.plugin.name })
        pluginLatencyMs = $state.pluginLatencySamples * 1000.0 / $state.streams.sampleRate
        streams = $state.streams
        # What the engine itself showed while the probe measured, in ms.
        reportedLatencyMs = $(if ($reported.Count) { ($reported | Sort-Object)[[int][Math]::Floor($reported.Count / 2)] } else { $null })
        reportedLatencyRangeMs = $(if ($reported.Count) { @(($reported | Measure-Object -Minimum).Minimum, ($reported | Measure-Object -Maximum).Maximum) } else { $null })
        # The same over the last third, once a measured cable delay has had time to arrive.
        reportedLatencyLastThirdMs = $(if ($reported.Count -ge 3) { $tail = @($reported | Select-Object -Last ([int][Math]::Floor($reported.Count / 3)) | Sort-Object); $tail[[int][Math]::Floor($tail.Count / 2)] } else { $null })
        settleSeconds = $SettleSeconds
        underrunsWhileSettling = $settled.underruns
        underrunsWhileMeasuring = $after.underruns - $settled.underruns
        measured = Get-Content -Raw $out | ConvertFrom-Json
    }
    $json = $result | ConvertTo-Json -Depth 8
    if ($OutputPath) { $json | Set-Content -LiteralPath $OutputPath }
    $json
}
finally {
    if ($pipe -and $pipe.IsConnected) { try { Invoke-Engine 'engine.shutdown' | Out-Null } catch { } }
    if ($meterView) { $meterView.Dispose() }
    if ($meterMap) { $meterMap.Dispose() }
    if ($pipe) { $pipe.Dispose() }
    if ($process -and -not $process.WaitForExit(15000)) { Stop-Process -Id $process.Id -Force }
    Remove-Item -Recurse -Force -LiteralPath $work -ErrorAction SilentlyContinue
}
