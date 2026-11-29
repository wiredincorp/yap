<#
.SYNOPSIS
Runs a muted capture/render stability diagnostic and records reproducible metadata.
.EXAMPLE
./bench/soak.ps1 -Seconds 3600 -Configuration Release
#>
[CmdletBinding()]
param(
    [ValidateRange(1, 86400)][int]$Seconds = 60,
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Release',
    [switch]$DefaultPeriod,
    [string]$CaptureDeviceId,
    [string]$RenderDeviceId,
    [switch]$Monitor,
    [string]$MonitorDeviceId,
    [switch]$TraceRender,
    [string]$OutputPath
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$profile = if ($Configuration -eq 'Release') { 'release' } else { 'debug' }
$engine = Join-Path $repo "target/$profile/yap-engine.exe"
if (-not (Test-Path $engine)) { throw "Build the $Configuration engine first with ./build.ps1 -Configuration $Configuration" }
if (-not $OutputPath) { $OutputPath = Join-Path $PSScriptRoot "tmp/soak-$(Get-Date -Format 'yyyyMMdd-HHmmss').json" }
$destination = [IO.Path]::GetFullPath($OutputPath)
New-Item -ItemType Directory -Force (Split-Path $destination -Parent) | Out-Null
$arguments = @('--soak', "$Seconds")
if ($DefaultPeriod) { $arguments += '--default-period' }
if ($CaptureDeviceId) { $arguments += @('--capture-device', $CaptureDeviceId) }
if ($RenderDeviceId) { $arguments += @('--render-device', $RenderDeviceId) }
if ($MonitorDeviceId) { $arguments += @('--monitor-device', $MonitorDeviceId) }
elseif ($Monitor) { $arguments += '--monitor' }
if ($TraceRender) { $arguments += '--trace-render' }

$os = Get-CimInstance Win32_OperatingSystem
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1 -ExpandProperty Name
$drivers = Get-CimInstance Win32_PnPSignedDriver -Filter "DeviceClass='MEDIA'" |
    Select-Object DeviceName, DriverVersion, Manufacturer
$head = git -C $repo rev-parse HEAD
$dirty = [bool](git -C $repo status --porcelain)
$power = (powercfg /getactivescheme) -join ' '
$hash = (Get-FileHash -LiteralPath $engine -Algorithm SHA256).Hash
$started = [DateTime]::UtcNow.ToString('o')
$PSNativeCommandUseErrorActionPreference = $false
$raw = & $engine @arguments
$engineExit = $LASTEXITCODE
if (-not $raw) { throw "Engine produced no report (exit $engineExit)" }
$report = ($raw -join "`n") | ConvertFrom-Json
[ordered]@{
    startedUtc = $started
    gitHead = $head
    dirty = $dirty
    engineSha256 = $hash
    engineArguments = $arguments
    exitCode = $engineExit
    configuration = $Configuration
    windows = "$($os.Caption) $($os.Version) build $($os.BuildNumber)"
    cpu = $cpu
    powerPlan = $power
    audioDrivers = @($drivers)
    report = $report
    note = 'Muted software-path diagnostic. No loopback latency or audible signal integrity measurement.'
} | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath $destination
Write-Host "Saved $destination"
Write-Host "Clean: $($report.clean); capture gaps: $($report.stats.captureGlitches); underruns: $($report.stats.underruns); dropped frames: $($report.stats.droppedFrames)"
if ($report.monitor) {
    $monitorStats = $report.monitor.stats
    Write-Host "Monitor failed: $($monitorStats.failed); underruns: $($monitorStats.underruns); dropped frames: $($monitorStats.droppedFrames)"
}
exit $engineExit
