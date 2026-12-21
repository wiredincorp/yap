param([Parameter(Mandatory)][string]$AppPath, [switch]$ScanPlugins)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
$catalog = @(@{path='C:/test/plugin.vst3';classId='test';name='Example effect';vendor='Example vendor';subCategories='Fx'})
$null = New-YapSession -AppPath $AppPath -Name compact -Settings @{
    version=1; audio=@{enabled=$false; gainDb=-24; chain=@{bypassed=$false; effects=@(@{kind='gain';gainDb=-6})}}
} -Ui @{Width=640;Height=540;Scale=150} -Catalog $catalog

function Show-PageControl([string]$Page, [scriptblock]$FindControl) {
    $viewer = Get-Id $Page
    $scroll = $viewer.GetCurrentPattern([System.Windows.Automation.ScrollPattern]::Pattern)
    # WinUI also reports a nonempty rectangle for controls below the viewport.
    # Scroll until the requested control actually fits in the visible part.
    for ($step = 0; $step -lt 80; $step++) {
        $control = & $FindControl
        if ($control -and -not $control.Current.BoundingRectangle.IsEmpty) {
            [object]$item = $null
            if ($step -eq 0 -and $control.TryGetCurrentPattern([System.Windows.Automation.ScrollItemPattern]::Pattern, [ref]$item)) {
                $item.ScrollIntoView()
                Invoke-Pump 500
                continue
            }
            # The ScrollViewer's UIA rectangle can cover its entire content.
            $bounds = $control.Current.BoundingRectangle
            $window = (Get-YapSession).Window.Current.BoundingRectangle
            if ($bounds.Top -ge $window.Top -and $bounds.Bottom -le $window.Bottom) { return }
        }
        if ($scroll.Current.VerticalScrollPercent -ge 100) { break }
        $scroll.Scroll([System.Windows.Automation.ScrollAmount]::NoAmount, [System.Windows.Automation.ScrollAmount]::SmallIncrement)
        Invoke-Pump 250
    }
    throw "The control could not be reached by scrolling $Page"
}

function Reset-PageScroll([string]$Page) {
    $null = Wait-Until { (Find-Id $Page).Current.IsEnabled } "the $Page page to be ready"
    $scroll = (Get-Id $Page).GetCurrentPattern([System.Windows.Automation.ScrollPattern]::Pattern)
    for ($step = 0; $step -lt 20 -and $scroll.Current.VerticalScrollPercent -gt 0; $step++) {
        $scroll.Scroll([System.Windows.Automation.ScrollAmount]::NoAmount, [System.Windows.Automation.ScrollAmount]::LargeDecrement)
        Invoke-Pump 250
    }
}

function Invoke-ReadyButton([string]$Id) {
    $button = Wait-Until {
        $element = Find-Id $Id
        if ($element -and $element.Current.IsEnabled) { $element }
    } "#$Id to be enabled" 15
    Invoke-Element $button
}

try {
    Start-YapApp
    Set-YapWindowSize 420 600
    Switch-YapSettings
    Assert-WithinWindow @('AppearanceTab','AudioTab','PluginsTab','AboutButton') 'compact Settings' -HorizontalOnly
    Select-Element (Get-Id 'PluginsTab')
    Assert-WithinWindow @('ScanPluginsButton') 'compact Plugins' -Names @('Search plugins')
    Show-PageControl 'PluginsScroll' { Find-Name 'Add Example effect to chain' }
    Assert-WithinWindow @() 'compact plugin results' -Names @('Add Example effect to chain')
    Select-Element (Get-Id 'AudioTab')
    foreach ($id in 'InputChannelsChoice','GainDb','RefreshDevicesButton') {
        Show-PageControl 'AudioScroll' { Find-Id $id }
        Assert-WithinWindow @($id) 'compact Audio'
    }
    Show-PageControl 'AudioScroll' { Find-Name 'Refresh devices' }
    Assert-WithinWindow @() 'compact Audio controls' -Names @('Refresh devices')
    Write-Host 'PASS Settings controls fit and are reachable by scrolling at 420x600 and 150%'

    # Ending only this test session's engine exercises the app's real
    # disconnected state and the recovery action without touching user audio.
    # Audio stops first: killing an engine that still streams can leave the
    # interface's driver stuck until it is unplugged (seen with ASIO drivers).
    $app = Get-YapSession
    $null = Send-YapRequest 'audio.stop'
    Stop-Process -Id $app.EnginePid
    $reconnect = Get-Name 'Reconnect'
    Assert-WithinWindow @() 'engine disconnect in Settings' -Names @('Reconnect')
    Invoke-Element $reconnect
    $null = Wait-Until { (Find-Id 'PlayButton').Current.IsEnabled } 'transport to recover'
    $app.EnginePid = [uint32](Send-YapRequest 'engine.hello').result.pid
    Write-Host 'PASS Settings exposes the engine error and allows reconnection'

    if ($ScanPlugins) {
        Select-Element (Get-Id 'PluginsTab')
        Show-PageControl 'PluginsScroll' { Find-Id 'ScanPluginsButton' }
        Invoke-Element (Get-Id 'ScanPluginsButton')
        $null = Wait-Until {
            $status = Find-Id 'PluginStatus'
            if ($status.Current.Name -match '^Scan failed:') { throw $status.Current.Name }
            $status.Current.Name -match '^Found \d+ effects in \d+ VST3 files\.$'
        } 'plugin scan to finish' 240
        Write-Host "PASS Plugin scan completed with no saved folder list: $((Get-Id 'PluginStatus').Current.Name)"
    }

    Switch-YapSettings
    Show-YapView Routing
    Invoke-Element (Get-Id 'PresetMenu')
    Show-PageControl 'PresetPanel' { Find-Id 'PresetName' }
    Set-Text (Get-Id 'PresetName') 'voice'
    Show-PageControl 'PresetPanel' { Find-Id 'SavePresetButton' }
    Invoke-ReadyButton 'SavePresetButton'
    $null = Wait-Until { (Send-YapRequest 'presets.list').result.names -contains 'voice' } 'preset save'
    Write-Host 'PASS The compact preset panel saves the current chain'

    Reset-PageScroll 'PresetPanel'
    Show-PageControl 'PresetPanel' { Find-Id 'ExportPresetButton' }
    Invoke-ReadyButton 'ExportPresetButton'
    Show-PageControl 'PresetPanel' { Find-Id 'PresetJson' }
    $text = (Get-Id 'PresetJson').GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value
    $preset = $text | ConvertFrom-Json
    if ($preset.name -ne 'voice' -or $preset.chain.effects[0].gainDb -ne -6) { throw 'Exported JSON did not match the saved chain' }
    $preset.name = 'quiet'
    $preset.chain.effects[0].gainDb = -12
    Set-Text (Get-Id 'PresetJson') ($preset | ConvertTo-Json -Depth 10 -Compress)
    Show-PageControl 'PresetPanel' { Find-Name 'Import JSON' }
    Invoke-ReadyButton 'ImportPresetButton'
    $null = Wait-Until { (Send-YapRequest 'presets.list').result.names -contains 'quiet' } 'preset import'

    Reset-PageScroll 'PresetPanel'
    Select-Choice 'ManagedPreset' 'quiet'
    Show-PageControl 'PresetPanel' { Find-Id 'LoadPresetButton' }
    Invoke-ReadyButton 'LoadPresetButton'
    $null = Wait-Until {
        $settings = (Send-YapRequest 'audio.getState').result.settings
        $settings.chain.effects[0].gainDb -eq -12 -and $settings.muted -and $settings.gainDb -eq -24
    } 'loaded preset with routing levels and mute preserved'
    Reset-PageScroll 'PresetPanel'
    Invoke-Element (Get-Name 'Close presets')
    Assert-WithinWindow @((Get-YapInputId),(Get-YapOutputId),'PresetChoice') 'return to compact routing'
    Write-Host 'PASS Presets save, export, import, and load in compact Routing'
} catch {
    # Report the real failure even when the window cannot be captured (for
    # example after the app exited); a capture error must not replace it.
    $failure = $_
    try { $null = Save-YapCapture 'bench/tmp/compact-workflows-failure.png' }
    catch { Write-Warning "No failure capture: $($_.Exception.Message)" }
    throw $failure
} finally {
    Stop-YapApp
}

$session = New-YapSession -AppPath $AppPath -Name compact-first-run -Settings @{
    version=1; audio=@{enabled=$false}
} -Ui @{Width=420;Height=600;Scale=150}
$endpoints = Join-Path $session.Profile 'cable-endpoints.json'
'[]' | Set-Content -LiteralPath $endpoints
try {
    Start-YapApp -Environment @{YAP_UI_TEST_CABLE_ENDPOINTS=$endpoints}
    Set-YapWindowSize 420 600
    Assert-WithinWindow @('CompactCableHint', 'AddEffect', 'MicOverview') 'compact first-run setup and add effect'
    $null = Open-YapEffectBrowser
    Assert-WithinWindow @('EffectBrowserList') 'compact first run' -Names @('Search effects','Close effect browser')
    if ((Get-Id 'EffectBrowserList').Current.BoundingRectangle.Height -lt 60) { throw 'The first-run notice squeezed out the effect results' }
    Invoke-Element (Get-Name 'Close effect browser')
    Assert-WithinWindow @('CompactCableHint', 'AddEffect', 'MicOverview') 'compact first-run setup and add effect'
    Write-Host 'PASS The effect browser fits during setup and closing it restores the cable notice'
} finally {
    Stop-YapApp
}
