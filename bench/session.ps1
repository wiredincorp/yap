<#
.SYNOPSIS
Runs one engine through a long session of plugin stacking and config switching
and reports load times, memory growth and gaps in the audio.

.DESCRIPTION
Starts the given engine build on a private pipe with nothing saved, muted, on
the given devices. Then, -Cycles times, it:

  1. switches between the configs in $configs, each with new plugin instances,
     the way loading a preset does;
  2. every third cycle also stacks four plugins on top of the current config;
  3. lists the parameters of every plugin, as the app does for its controls.

After each switch it records how long the switch took (until the engine
answered), and after each cycle the engine's private memory, handles, threads
and audio counters. Audio keeps running throughout, so underruns and dropped
frames show whether switching disturbs it.

Plugins are loaded once, untimed, before the first cycle, so module loading
from disk is in "coldLoadMs" only.

.EXAMPLE
./bench/session.ps1 -Engine target/release/yap-engine.exe -Capture $mic -Render $cable -OutputPath session.json
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Engine,
    [Parameter(Mandatory)][string]$Capture,
    [Parameter(Mandatory)][string]$Render,
    [ValidateRange(2, 1000)][int]$Cycles = 30,
    [ValidateRange(0, 60)][double]$PauseSeconds = 0.5,
    [string]$Extra,
    [string]$OutputPath
)
$ErrorActionPreference = 'Stop'
$Engine = (Resolve-Path $Engine).Path

$vst3 = 'C:/Program Files/Common Files/VST3'
$library = [ordered]@{
    'RC-20 Retro Color' = @("$vst3/RC-20 Retro Color.vst3", '01EFCDAB8291EBFA786C6E4178615243', 'XLN Audio')
    'Fresh Air' = @("$vst3/Slate Digital/Fresh Air.vst3", 'F2A24CCD9800AC4900439BB9001CB96A', 'Slate Digital')
    'soothe2' = @("$vst3/oeksound/soothe2_x64.vst3", '01EFCDAB8291EBFA4F656B5353746842', 'oeksound')
    'Auto-Tune Pro' = @("$vst3/Antares/Auto-Tune Pro.vst3", '415453563854413175746F2D54756E65', 'Antares')
}
$installed = @($library.Keys | Where-Object { Test-Path -LiteralPath $library[$_][0] })
if ($installed.Count -lt 2) { throw 'At least two of the known plugins must be installed' }
function New-Plugin([string]$Name) {
    # No ID: the engine makes a fresh instance, as it does for a loaded preset.
    @{ kind = 'plugin'; enabled = $true; plugin = @{ path = $library[$Name][0]; classId = $library[$Name][1]; name = $Name; vendor = $library[$Name][2] } }
}
$builtIns = @(
    @{ kind = 'highPass'; enabled = $true }, @{ kind = 'equalizer'; enabled = $true; gainDb = 3; frequencyHz = 3000 },
    @{ kind = 'compressor'; enabled = $true }, @{ kind = 'limiter'; enabled = $true })
$configs = [ordered]@{
    'one plugin' = { @(New-Plugin $installed[0]) }
    'two plugins' = { @(New-Plugin $installed[1]) + @(New-Plugin $installed[-1]) }
    'built-in only' = { $builtIns }
    'mixed' = { $builtIns[0..1] + @(New-Plugin $installed[1 % $installed.Count]) + $builtIns[2..3] }
}

$pipeName = "MicChain.Session.$PID"
$process = $null; $pipe = $null; $map = $null
$script:nextId = 0
function Invoke-Engine([string]$Method, $Params = @{}) {
    $id = ++$script:nextId
    $script:writer.WriteLine((@{ id = $id; method = $Method; params = $Params } | ConvertTo-Json -Depth 12 -Compress))
    while ($null -ne ($line = $script:reader.ReadLine())) {
        # Skip events cheaply: they can be long and arrive often.
        if (-not $line.StartsWith("{`"id`":$id,") -and $line -notmatch "`"id`":\s*$id\b") { continue }
        $message = $line | ConvertFrom-Json
        if ($message.id -eq $id) {
            if ($message.error) { throw "$Method failed: $($message.error.message)" }
            return $message.result
        }
    }
    throw "$Method got no reply: the engine closed the pipe"
}
function Set-Config($Effects) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $state = Invoke-Engine 'chain.set' @{ bypassed = $false; effects = @($Effects) }
    $watch.Stop()
    $problems = @($state.plugins | Where-Object { -not $_.loaded } | ForEach-Object { $_.error })
    if ($problems) { throw "A plugin did not load: $($problems -join '; ')" }
    foreach ($plugin in $state.plugins) { Invoke-Engine 'plugins.parameters' @{ id = $plugin.id } | Out-Null }
    $watch.Elapsed.TotalMilliseconds
}
function Get-Counters {
    # Read-only. The twelve u64 values end the block.
    $view = $map.CreateViewAccessor(0, 0, 'Read')
    try {
        $value = { param($index) $view.ReadUInt64($script:valuesAt + 8 * $index) }
        [ordered]@{ captureGaps = & $value 2; droppedFrames = & $value 3; underruns = & $value 4 }
    }
    finally { $view.Dispose() }
}
try {
    $process = Start-Process $Engine -ArgumentList '--pipe', "\\.\pipe\$pipeName", '--ephemeral' -WindowStyle Hidden -PassThru
    $pipe = [IO.Pipes.NamedPipeClientStream]::new('.', $pipeName, 'InOut', 'Asynchronous')
    $pipe.Connect(20000)
    $utf8 = [Text.UTF8Encoding]::new($false)
    $script:reader = [IO.StreamReader]::new($pipe, $utf8)
    $script:writer = [IO.StreamWriter]::new($pipe, $utf8)
    $script:writer.AutoFlush = $true
    $meters = Invoke-Engine 'meters.open'
    $map = [IO.MemoryMappedFiles.MemoryMappedFile]::OpenExisting($meters.name, 'Read')
    $script:valuesAt = $meters.byteLength - 12 * 8

    $audio = [ordered]@{ muted = $true; captureDeviceId = $Capture; renderDeviceId = $Render; monitorEnabled = $false }
    if ($Extra) { ($Extra | ConvertFrom-Json).PSObject.Properties | ForEach-Object { $audio[$_.Name] = $_.Value } }
    Invoke-Engine 'audio.configure' $audio | Out-Null
    $idle = $process.PrivateMemorySize64
    $cold = [ordered]@{}
    foreach ($name in $installed) { $cold[$name] = [Math]::Round((Set-Config @(New-Plugin $name)), 1) }
    Set-Config $builtIns | Out-Null
    $state = Invoke-Engine 'audio.start'
    if ($state.status -ne 'running') { throw "Audio did not start: $($state.error)" }
    Start-Sleep -Seconds 12
    $before = Get-Counters

    $switches = [Collections.Generic.List[object]]::new()
    $samples = [Collections.Generic.List[object]]::new()
    for ($cycle = 1; $cycle -le $Cycles; $cycle++) {
        foreach ($name in $configs.Keys) {
            $switches.Add([pscustomobject]@{ config = $name; ms = (Set-Config (& $configs[$name])) })
            Start-Sleep -Seconds $PauseSeconds
        }
        if ($cycle % 3 -eq 0) {
            $stack = @(0..3 | ForEach-Object { New-Plugin $installed[$_ % $installed.Count] })
            $switches.Add([pscustomobject]@{ config = 'stack of 4'; ms = (Set-Config $stack) })
            Start-Sleep -Seconds $PauseSeconds
        }
        Set-Config $builtIns | Out-Null
        Start-Sleep -Seconds 1 # lets released instances go
        $process.Refresh()
        $samples.Add([pscustomobject]@{
                cycle = $cycle
                privateMB = [Math]::Round($process.PrivateMemorySize64 / 1MB, 2)
                handles = $process.HandleCount
                threads = $process.Threads.Count
            })
    }
    $after = Get-Counters

    # A straight line through the second half, once caches have filled.
    $late = @($samples | Select-Object -Skip ([int]($Cycles / 2)))
    $n = $late.Count
    $meanX = ($late.cycle | Measure-Object -Average).Average
    $meanY = ($late.privateMB | Measure-Object -Average).Average
    $top = 0.0; $bottom = 0.0
    foreach ($s in $late) { $top += ($s.cycle - $meanX) * ($s.privateMB - $meanY); $bottom += [Math]::Pow($s.cycle - $meanX, 2) }
    $slope = if ($bottom) { $top / $bottom } else { 0 }

    $result = [ordered]@{
        engine = $Engine
        engineSha256 = (Get-FileHash -LiteralPath $Engine).Hash
        measuredUtc = [DateTime]::UtcNow.ToString('o')
        plugins = $installed
        cycles = $Cycles
        switchesTotal = $switches.Count
        idlePrivateMB = [Math]::Round($idle / 1MB, 2)
        coldLoadMs = $cold
        switchMs = @($switches | Group-Object config | ForEach-Object {
                $sorted = @($_.Group.ms | Sort-Object)
                [ordered]@{
                    config = $_.Name; count = $sorted.Count
                    median = [Math]::Round($sorted[[int](($sorted.Count - 1) * 0.5)], 1)
                    p95 = [Math]::Round($sorted[[int](($sorted.Count - 1) * 0.95)], 1)
                    max = [Math]::Round($sorted[-1], 1)
                }
            })
        memory = [ordered]@{
            firstCycle = $samples[0]
            lastCycle = $samples[-1]
            growthMBPerCycleSecondHalf = [Math]::Round($slope, 4)
            perCycle = $samples
        }
        audio = [ordered]@{
            underruns = $after.underruns - $before.underruns
            droppedFrames = $after.droppedFrames - $before.droppedFrames
            captureGaps = $after.captureGaps - $before.captureGaps
        }
    }
    $json = $result | ConvertTo-Json -Depth 8
    if ($OutputPath) { $json | Set-Content -LiteralPath $OutputPath }
    $json
}
finally {
    if ($pipe -and $pipe.IsConnected) { try { Invoke-Engine 'engine.shutdown' | Out-Null } catch { } }
    if ($map) { $map.Dispose() }
    if ($pipe) { $pipe.Dispose() }
    if ($process -and -not $process.WaitForExit(15000)) { Stop-Process -Id $process.Id -Force }
}
