<#
.SYNOPSIS
Checks the mixer quarantine and Retry action with a deliberately crashed
fixture in a separate profile and engine. Audio stays stopped and muted.
#>
[CmdletBinding()]
param(
    [string]$AppPath = 'app/MicChain.App/bin/x64/Release/net10.0-windows10.0.26100.0/win-x64/yap.exe',
    [string]$ScreenshotDirectory = 'bench/tmp/plugin-quarantine'
)

$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
$repo = Split-Path $PSScriptRoot -Parent
$fixture = Join-Path $repo 'target/release/yap_crash_fixture.dll'
if (-not (Test-Path $fixture)) { throw 'Build the Release workspace before running this check.' }
$date = Get-Date -Format 'yyyy-MM-dd'
$null = New-Item -ItemType Directory -Force $ScreenshotDirectory
$effects = foreach ($name in 'Crasher', 'Survivor') {
    @{
        kind = 'plugin'
        enabled = $true
        plugin = @{
            id = $name.ToLowerInvariant()
            path = $fixture
            classId = '43706179617268734669787475726550'
            name = $name
            vendor = 'yap fixture'
        }
    }
}

$null = New-YapSession -AppPath $AppPath -Name quarantine -Ui @{ Width = 1180; Height = 760 } -Settings @{
    version = 1
    audio = @{ enabled = $false; chain = @{ bypassed = $false; effects = @($effects) } }
}
try {
    Start-YapApp
    $state = (Send-YapRequest 'audio.getState').result
    if ($state.status -ne 'stopped' -or -not $state.settings.muted -or $state.settings.monitorEnabled) {
        throw 'The isolated route must be stopped and muted, with monitoring off.'
    }
    if (-not $state.plugins[0].loaded -or -not $state.plugins[1].loaded) {
        throw 'Both instances of the crash fixture must load.'
    }
    try {
        $null = Send-YapRequest 'plugins.setParameter' @{ id = 'crasher'; paramId = 1; value = 1 }
        throw 'The crash fixture unexpectedly returned a reply.'
    } catch {
        if ($_.Exception.Message -notlike 'The engine closed the pipe during*') { throw }
    }
    Invoke-Element (Get-Name 'Reconnect')
    $null = Wait-Until {
        try { (Send-YapRequest 'audio.getState').result.plugins[0].quarantined } catch { $false }
    } 'only the failed instance to recover as quarantined'
    $state = (Send-YapRequest 'audio.getState').result
    if ($state.pluginsSuspended -or -not $state.plugins[1].loaded) {
        throw 'The survivor must load without a global pause.'
    }
    Select-Element (Get-Name 'Edit Crasher 1')
    $null = Get-Name 'Stopped after a crash'
    $retry = Get-Name 'Retry'
    Save-YapCapture (Join-Path $ScreenshotDirectory "$date-yap-quarantined.png")
    Invoke-Element $retry
    $null = Wait-Until { (Send-YapRequest 'audio.getState').result.plugins[0].loaded } 'the retried instance to load'
    $null = Get-Name 'Crasher loaded again.'
    if (Find-Name 'Retry') { throw 'Retry is still offered for a running plugin.' }
    Save-YapCapture (Join-Path $ScreenshotDirectory "$date-yap-plugin-retried.png")
    Write-Host 'PASS  Only the crashed instance was quarantined, and Retry reloaded it.'
} finally {
    Stop-YapApp
}
