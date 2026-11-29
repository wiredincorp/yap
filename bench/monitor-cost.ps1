<#
.SYNOPSIS
M3: CPU and scheduling cost of the shared capture/fan-out monitor tap, monitor off vs on.

.DESCRIPTION
Alternates muted `yap-engine --soak` runs without and with `--monitor`
(the monitor tap plays at zero gain), all with `--trace-render`, on the
default capture/playback endpoints, or the playback endpoint given by
-MonitorDeviceId. Nothing is audible and no Windows device setting changes.
Per run it keeps: process CPU over the steady window, CPU time and cycles of
each stream thread (capture, render, monitor), main-path gaps, monitor
counters, and the spacing of main render wakes from the bounded trace.

.EXAMPLE
./bench/monitor-cost.ps1 -Seconds 30 -Repeats 3 -OutputPath bench/results/2026-11-17-yap-monitor-cost.json
#>
[CmdletBinding()]
param(
    [ValidateRange(5, 3600)][int]$Seconds = 30,
    [ValidateRange(1, 20)][int]$Repeats = 3,
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Release',
    [switch]$DefaultPeriod,
    [string]$MonitorDeviceId,
    [string]$OutputPath
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$profile = if ($Configuration -eq 'Release') { 'release' } else { 'debug' }
$engine = Join-Path $repo "target/$profile/yap-engine.exe"
if (-not (Test-Path $engine)) { throw "Build the $Configuration engine first with ./build.ps1 -Configuration $Configuration" }
if (-not $OutputPath) { $OutputPath = Join-Path $PSScriptRoot "tmp/monitor-cost-$(Get-Date -Format 'yyyyMMdd-HHmmss').json" }
$destination = [IO.Path]::GetFullPath($OutputPath)
New-Item -ItemType Directory -Force (Split-Path $destination -Parent) | Out-Null

function Get-Percentile([double[]]$Sorted, [double]$Q) {
    if (-not $Sorted.Count) { return $null }
    $Sorted[[int][Math]::Round(($Sorted.Count - 1) * $Q)]
}

function Invoke-Soak([bool]$Monitor) {
    $arguments = @('--soak', "$Seconds", '--trace-render')
    if ($DefaultPeriod) { $arguments += '--default-period' }
    if ($Monitor) { $arguments += if ($MonitorDeviceId) { @('--monitor-device', $MonitorDeviceId) } else { '--monitor' } }
    $raw = & $engine @arguments
    $exit = $LASTEXITCODE
    if (-not $raw) { throw "Engine produced no report (exit $exit)" }
    $report = ($raw -join "`n") | ConvertFrom-Json
    # Main render wake spacing from the bounded trace, then drop the raw trace.
    $times = @($report.renderTrace | ForEach-Object { [double]$_.elapsedUs })
    $gaps = [double[]]@(@(for ($i = 1; $i -lt $times.Count; $i++) { $times[$i] - $times[$i - 1] }) | Sort-Object)
    $report.PSObject.Properties.Remove('renderTrace')
    $threads = [ordered]@{}
    foreach ($t in $report.threads) {
        $threads[$t.name] = [ordered]@{
            cpuSeconds = $t.cpuSeconds
            cpuPercentOfOneCore = 100 * $t.cpuSeconds / $report.seconds
            megacyclesPerSecond = $t.cycles / 1e6 / $report.seconds
        }
    }
    [ordered]@{
        monitor = $Monitor
        exitCode = $exit
        seconds = $report.seconds
        clean = $report.clean
        steadyCpuSeconds = $report.steadyCpuSeconds
        steadyCpuPercentOfOneCore = 100 * $report.steadyCpuSeconds / $report.seconds
        threads = $threads
        renderWakeIntervalUs = [ordered]@{
            samples = $gaps.Count
            mean = if ($gaps.Count) { ($gaps | Measure-Object -Average).Average } else { $null }
            p50 = Get-Percentile $gaps 0.50
            p99 = Get-Percentile $gaps 0.99
            p999 = Get-Percentile $gaps 0.999
            max = if ($gaps.Count) { $gaps[-1] } else { $null }
        }
        report = $report
    }
}

$started = [DateTime]::UtcNow.ToString('o')
$runs = @()
for ($i = 0; $i -lt $Repeats; $i++) {
    foreach ($monitor in $false, $true) {
        Write-Host "Run $($i + 1)/$Repeats, monitor $(if ($monitor) { 'on' } else { 'off' })"
        $runs += Invoke-Soak $monitor
    }
}

function Get-Summary([object[]]$Set) {
    $names = $Set | ForEach-Object { $_.threads.Keys } | Sort-Object -Unique
    $threadSummary = [ordered]@{}
    foreach ($n in $names) {
        $values = @($Set | ForEach-Object { $_.threads[$n] } | Where-Object { $_ })
        $threadSummary[$n] = [ordered]@{
            meanCpuPercentOfOneCore = ($values | ForEach-Object { $_.cpuPercentOfOneCore } | Measure-Object -Average).Average
            meanMegacyclesPerSecond = ($values | ForEach-Object { $_.megacyclesPerSecond } | Measure-Object -Average).Average
        }
    }
    [ordered]@{
        runs = $Set.Count
        allClean = -not ($Set | Where-Object { -not $_.clean })
        meanSteadyCpuPercentOfOneCore = ($Set | ForEach-Object { $_.steadyCpuPercentOfOneCore } | Measure-Object -Average).Average
        threads = $threadSummary
        meanRenderWakeP99Us = ($Set | ForEach-Object { $_.renderWakeIntervalUs.p99 } | Measure-Object -Average).Average
        worstRenderWakeMaxUs = ($Set | ForEach-Object { $_.renderWakeIntervalUs.max } | Measure-Object -Maximum).Maximum
        mainUnderruns = ($Set | ForEach-Object { $_.report.stats.underruns } | Measure-Object -Sum).Sum
        mainCaptureGlitches = ($Set | ForEach-Object { $_.report.stats.captureGlitches } | Measure-Object -Sum).Sum
        monitorUnderruns = ($Set | ForEach-Object { $_.report.monitor.stats.underruns } | Measure-Object -Sum).Sum
        monitorDroppedFrames = ($Set | ForEach-Object { $_.report.monitor.stats.droppedFrames } | Measure-Object -Sum).Sum
    }
}
$off = Get-Summary @($runs | Where-Object { -not $_.monitor })
$on = Get-Summary @($runs | Where-Object { $_.monitor })

$os = Get-CimInstance Win32_OperatingSystem
[ordered]@{
    startedUtc = $started
    gitHead = (git -C $repo rev-parse HEAD)
    dirty = [bool](git -C $repo status --porcelain)
    engineSha256 = (Get-FileHash -LiteralPath $engine -Algorithm SHA256).Hash
    configuration = $Configuration
    windows = "$($os.Caption) $($os.Version) build $($os.BuildNumber)"
    cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1 -ExpandProperty Name)
    logicalProcessors = [Environment]::ProcessorCount
    powerPlan = (powercfg /getactivescheme) -join ' '
    audioDrivers = @(Get-CimInstance Win32_PnPSignedDriver -Filter "DeviceClass='MEDIA'" | Select-Object DeviceName, DriverVersion, Manufacturer)
    secondsPerRun = $Seconds
    repeats = $Repeats
    order = 'alternating off, on'
    summary = [ordered]@{
        monitorOff = $off
        monitorOn = $on
        steadyCpuPercentDelta = $on.meanSteadyCpuPercentOfOneCore - $off.meanSteadyCpuPercentOfOneCore
    }
    runs = $runs
    measured = 'Muted soak of the real capture->render path with an empty chain, without and with the monitor tap (zero gain). Process CPU over the steady window (GetProcessTimes), per stream thread cycles (QueryThreadCycleTime; the GetThreadTimes CPU figures are clock-tick quantized and only indicative), main render wake spacing from the bounded render trace, main and monitor gap counters.'
    notMeasured = 'No audible monitoring or listening; no physical loopback latency; no context-switch counts or DPC/ISR time; the monitor and main output use the endpoint(s) named in each report (the same endpoint unless -MonitorDeviceId is given); other processes, including a running yap engine, share the machine.'
} | ConvertTo-Json -Depth 14 | Set-Content -LiteralPath $destination
Write-Host "Saved $destination"
Write-Host ("Steady CPU (% of one core): off {0:N3}, on {1:N3}" -f $off.meanSteadyCpuPercentOfOneCore, $on.meanSteadyCpuPercentOfOneCore)
