param([Parameter(Mandatory)][string]$AppPath, [string]$CapturePath)

# Checks the input channel choices in the stream menu and on Settings › Audio.
# Needs a default recording device with two or more channels; audio stays
# stopped and muted, so nothing is heard.
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
$settings = @{ version = 1; audio = @{ enabled = $false } }
$null = New-YapSession -AppPath $AppPath -Name channels -Settings $settings -Ui @{ Width = 1100; Height = 820 }
function Read-Audio { (Send-YapRequest 'audio.getState').result }
try {
    Start-YapApp
    Set-YapWindowSize 1100 820
    $inputs = @((Send-YapRequest 'devices.list').result.devices | Where-Object { $_.flow -eq 'capture' -and $_.isDefault })
    if (-not $inputs -or $inputs[0].mixFormat.channels -lt 2) { Write-Host 'SKIP the default recording device has one channel'; return }
    if ((Read-Audio).settings.inputChannels -ne 'mono') { throw 'A fresh profile does not default to mono' }

    # The stream menu: Input channels › Mono · Both mixed.
    $condition = [System.Windows.Automation.AndCondition]::new((Get-YapSession).Filter,
        [System.Windows.Automation.PropertyCondition]::new($Uia::NameProperty, 'Input channels'),
        [System.Windows.Automation.PropertyCondition]::new($Uia::ControlTypeProperty, [System.Windows.Automation.ControlType]::MenuItem))
    # Off-screen light-dismiss menus can close as they open: retry the whole step.
    $items = $null
    $named = { param($n) $Desktop.FindFirst([System.Windows.Automation.TreeScope]::Descendants,
        [System.Windows.Automation.AndCondition]::new((Get-YapSession).Filter, [System.Windows.Automation.PropertyCondition]::new($Uia::NameProperty, $n))) }
    for ($attempt = 0; $attempt -lt 6 -and -not $items; $attempt++) {
        Invoke-Element (Get-Id 'StreamStatus')
        $sub = $null
        try { $sub = Wait-Until { $Desktop.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition) } 'the Input channels submenu' 5 } catch { continue }
        [object]$open = $null
        if ($sub.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$open)) { $open.Expand() }
        elseif ($sub.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$open)) { $open.Invoke() }
        else { throw "The Input channels submenu cannot be opened ($(($sub.GetSupportedPatterns() | ForEach-Object ProgrammaticName) -join ', '))" }
        Invoke-Pump 500
        $found = @('Mono · Input 1', 'Mono · Input 2', 'Mono · Both mixed', 'Stereo' | ForEach-Object { & $named $_ })
        if (@($found | Where-Object { $_ }).Count -eq 4) { $items = $found }
    }
    if (-not $items) { throw 'The stream menu did not show the four input channel choices' }
    if ($CapturePath) { Save-YapCapture $CapturePath }
    # Radio items take Toggle or SelectionItem rather than Invoke.
    $mix = Get-Name 'Mono · Both mixed'
    [object]$pick = $null
    if ($mix.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pick)) { $pick.Invoke() }
    elseif ($mix.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$pick)) { $pick.Select() }
    elseif ($mix.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$pick)) { $pick.Toggle() }
    else { throw "Mono · Both mixed cannot be chosen ($(($mix.GetSupportedPatterns() | ForEach-Object ProgrammaticName) -join ', '))" }
    Invoke-Pump 400
    $null = Wait-Until { (Read-Audio).settings.inputChannels -eq 'mix' } 'the mix choice to apply'

    # Settings › Audio shows it and can pick a single input. The stream menu
    # may still be closing, which swallows the first click on the logo.
    Invoke-Pump 800
    try { Switch-YapSettings } catch { Invoke-Pump 800; Switch-YapSettings }
    Select-Element (Get-Id 'AudioTab')
    $combo = Get-Id 'InputChannelsChoice'
    $shown = $combo.GetCurrentPattern([System.Windows.Automation.SelectionPattern]::Pattern).Current.GetSelection()
    if ($shown.Count -ne 1 -or $shown[0].Current.Name -ne 'Mono · Both mixed') { throw "Settings shows '$($shown[0].Current.Name)' instead of the mix" }
    Select-Choice 'InputChannelsChoice' 'Mono · Input 2'
    $null = Wait-Until { $a = (Read-Audio).settings; $a.inputChannels -eq 'mono' -and $a.captureChannel -eq 1 } 'input 2 to apply'
    Switch-YapSettings
    Stop-YapApp
    $saved = (Get-YapSavedSettings).audio
    if ($saved.inputChannels -ne 'mono' -or $saved.captureChannel -ne 1) { throw 'The choice was not saved' }
    Write-Host 'PASS input channels: mono by default, switched from the stream menu and Settings › Audio, and saved.'
}
finally {
    Stop-YapApp
}
