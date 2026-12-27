# Opens community presets next to an installed yap: with its own settings and
# presets in bench/tmp, its own engine, and audio off.
# Without -Local they are made up and in the app's memory. With it, they are from
# the real service, run on this PC in a window of its own (Ctrl+C there stops it).
# With -Staging one signs in to that at WorkOS, see docs/WORKOS-AUTHKIT.md.
# Usage: pwsh bench/community-demo.ps1 [-Local] [-Staging] [-Fresh] [-Light] [-Size 400x790]
param([switch]$Local, [switch]$Staging, [switch]$Fresh, [switch]$Light, [string]$Size = "1240x790")
$ErrorActionPreference = "Stop"

$root = Split-Path $PSScriptRoot
$app = Join-Path $root "target\debug\yap.exe"
$engine = Join-Path $root "target\debug\yap-engine.exe"
if (-not (Test-Path $app) -or -not (Test-Path $engine)) {
    throw "Build it first: cargo build --workspace"
}

$from = @("--community-demo")
if ($Local -or $Staging) {
    $service = "http://127.0.0.1:8798"
    $from = @("--community-api", $service)
    $answers = { try { (Invoke-RestMethod "$service/v1/health" -TimeoutSec 2).ok } catch { $false } }
    if ($Staging -and (& $answers)) {
        throw "Stop the service that is running first (Ctrl+C in its window): it may be the one with the test sign-in"
    }
    if (-not (& $answers)) {
        $script = Join-Path $root "community-api\dev\local.mjs"
        $window = Start-Process node -ArgumentList (@("`"$script`"") + @(if ($Staging) { "--staging" })) -PassThru
        $until = (Get-Date).AddMinutes(3)
        while (-not (& $answers)) {
            if ($window.HasExited -or (Get-Date) -gt $until) {
                throw "The service didn't start. Try: node community-api/dev/local.mjs$(if ($Staging) { ' --staging' })"
            }
            Start-Sleep -Milliseconds 500
        }
    }
}

$folder = Join-Path $PSScriptRoot "tmp\community-demo"
$data = Join-Path $folder "MicChain"
if ($Fresh -and (Test-Path $folder)) { Remove-Item $folder -Recurse -Force }
if (-not (Test-Path $data)) {
    New-Item -ItemType Directory -Force $data | Out-Null
    '{"SetupGuideSeen":true}' | Set-Content (Join-Path $data "ui.json")
    '{"version":1,"audio":{"enabled":false,"chain":{"bypassed":false,"effects":[{"kind":"highPass","frequencyHz":80},{"kind":"compressor","thresholdDb":-20,"ratio":3},{"kind":"limiter","ceilingDb":-1}]}}}' |
        Set-Content (Join-Path $data "settings.json")
}

$before = $env:APPDATA, $env:LOCALAPPDATA
try {
    $env:APPDATA = $env:LOCALAPPDATA = $folder
    $theme = if ($Light) { "--light" } else { "--dark" }
    Start-Process $app -WorkingDirectory $root -ArgumentList (@(
        "--pipe", "yap-community-demo", "--engine", "`"$engine`"", "--size", $Size, $theme
    ) + $from)
} finally {
    $env:APPDATA, $env:LOCALAPPDATA = $before
}
