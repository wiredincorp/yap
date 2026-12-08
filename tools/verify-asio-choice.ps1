param(
    [Parameter(Mandatory)][string]$AppPath,
    [string]$OutDir = 'bench/tmp/asio-choice'
)
# Checks the ASIO driver picker, declined-driver actions (including narrow
# window fit), and switching/persisting an installed ASIO driver while keeping
# the Auto engine preset. Uses the default input of this machine; the route is
# muted, as in every UI test session.
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
New-Item -ItemType Directory -Force $OutDir | Out-Null

$engine = Join-Path (Split-Path $AppPath) 'yap-engine.exe'
$devices = @(((& $engine --list-devices 2>$null) -join "`n") | ConvertFrom-Json)
$capture = $devices | Where-Object { $_.flow -eq 'capture' -and $_.isDefault } | Select-Object -First 1
if (-not $capture) { throw 'This check needs a default input device' }
$render = $devices | Where-Object { $_.flow -eq 'render' -and $_.name -match 'Steam Streaming|VB-Audio' } | Select-Object -First 1
if (-not $render) {
    $render = $devices | Where-Object { $_.flow -eq 'render' -and $_.isDefault } | Select-Object -First 1
}
if (-not $render) { throw 'This check needs a default output device' }

$null = New-YapSession -AppPath $AppPath -Name asio-choice -Settings @{
    version = 1
    audio = @{
        enabled = $true
        captureDeviceId = $capture.id
        renderDeviceId = $render.id
        enginePreset = 'auto'
        chain = @{ bypassed = $false; effects = @() }
    }
} -Ui @{ Width = 1000; Height = 760 }

function Show-PageControl([string]$Page, [scriptblock]$FindControl) {
    $scroll = (Get-Id $Page).GetCurrentPattern([System.Windows.Automation.ScrollPattern]::Pattern)
    for ($pass = 0; $pass -lt 2; $pass++) {
        for ($step = 0; $step -lt 80; $step++) {
            $control = & $FindControl
            if ($control -and -not $control.Current.BoundingRectangle.IsEmpty) { return $control }
            if (-not $scroll.Current.VerticallyScrollable -or $scroll.Current.VerticalScrollPercent -ge 100) { break }
            $scroll.Scroll([System.Windows.Automation.ScrollAmount]::NoAmount, [System.Windows.Automation.ScrollAmount]::SmallIncrement)
            Invoke-Pump 250
        }
        if ($pass -eq 0 -and $scroll.Current.VerticallyScrollable -and $scroll.Current.VerticalScrollPercent -gt 0) {
            for ($step = 0; $step -lt 30 -and $scroll.Current.VerticalScrollPercent -gt 0; $step++) {
                $scroll.Scroll([System.Windows.Automation.ScrollAmount]::NoAmount, [System.Windows.Automation.ScrollAmount]::LargeDecrement)
                Invoke-Pump 150
            }
        }
        else { break }
    }
    throw "The control could not be reached by scrolling $Page"
}

try {
    Start-YapApp
    $state = Wait-Until { $s = (Send-YapRequest 'audio.getState').result; if ($s.streams) { $s } } 'the streams to open' 30
    $drivers = @((Send-YapRequest 'asio.drivers').result.drivers)
    if ($drivers.Count -eq 0) {
        Write-Host 'SKIP No ASIO drivers installed on this machine'
        return
    }

    Switch-YapSettings
    Select-Element (Get-Id 'AudioTab')

    if ($state.streams.capture.asioTried) {
        $status = Show-PageControl 'AudioScroll' { Find-Id 'AsioStatus' }
        if ([string]::IsNullOrWhiteSpace($status.Current.Name)) { throw 'AsioStatus is empty when ASIO was declined' }
        $panel = Show-PageControl 'AudioScroll' { Find-Id 'AsioPanelButton' }
        $retry = Find-Id 'AsioRetryButton'
        if (-not $panel -or $panel.Current.BoundingRectangle.IsEmpty) { throw 'AsioPanelButton is not visible when ASIO was declined' }
        if (-not $retry -or $retry.Current.BoundingRectangle.IsEmpty) { throw 'AsioRetryButton is not visible when ASIO was declined' }
        $null = Save-YapCapture (Join-Path $OutDir 'declined.png')

        Set-YapWindowSize 420 760
        $null = Show-PageControl 'AudioScroll' { Find-Id 'AsioPanelButton' }
        Assert-WithinWindow @('AsioPanelButton', 'AsioRetryButton') '420x760 declined ASIO actions' -HorizontalOnly
        $null = Save-YapCapture (Join-Path $OutDir 'declined-narrow.png')
        Set-YapWindowSize 1000 760

        Write-Host "PASS Declined ASIO '$($state.streams.capture.asioTried)' shows notice and control panel / retry buttons that fit at 420 px"
    }

    $currentAsio = if ($state.streams.capture.asioTried) { $state.streams.capture.asioTried } else { $state.streams.capture.asioDriver }
    $others = @($drivers | Where-Object { $_ -ne $currentAsio })
    $pick = $others | Where-Object { $_ -match 'FL Studio|FlexASIO|ASIO4ALL' } | Select-Object -First 1
    if (-not $pick) { $pick = $others | Select-Object -First 1 }

    if (-not $pick) {
        Write-Host 'SKIP No alternate ASIO driver installed to switch to'
        return
    }

    $null = Show-PageControl 'AudioScroll' { Find-Id 'AsioDriverChoice' }
    Select-Choice 'AsioDriverChoice' $pick
    # Settings › Audio applies a change as it is made.

    $state = Wait-Until {
        $s = (Send-YapRequest 'audio.getState').result
        if ($s.streams -and $s.streams.capture.asioDriver -eq $pick) { $s }
    } "$pick to run the input" 30

    $saved = (Get-YapSavedSettings).audio
    if ($saved.asioDriver -ne $pick) { throw "Saved asioDriver was '$($saved.asioDriver)', expected '$pick'" }
    if ($state.settings.enginePreset -ne 'auto') { throw "Preset changed to '$($state.settings.enginePreset)' instead of staying 'auto'" }

    Invoke-Pump 500
    $null = Show-PageControl 'AudioScroll' { Find-Id 'AsioStatus' }
    $null = Save-YapCapture (Join-Path $OutDir 'selected-driver.png')
    Write-Host "PASS Picking '$pick' runs capture on it ($($state.streams.sampleRate) Hz, $($state.streams.capture.streamLatencyMs) ms), persists the choice, and keeps preset 'auto'"
}
finally {
    Stop-YapApp
}
