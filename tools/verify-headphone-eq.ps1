param([Parameter(Mandatory)][string]$AppPath, [string]$CapturePath, [ValidateSet('Dark', 'Light')][string]$Theme = 'Dark')

# Walks the Headphones page as a first-time user: find it, read what it needs,
# set it up, see a failure explained, edit the chain in wide and narrow
# windows, turn it off, and come back to an untouched Mic chain.
#
# Never audible and never changes Windows: the headphone route only ever uses
# endpoint IDs that do not exist, so the path cannot start, cannot play and
# never moves the Windows default output. The microphone stays stopped and muted.
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
$settings = @{ version = 1; audio = @{ enabled = $false; chain = @{ bypassed = $false; effects = @(@{ kind = 'gain'; gainDb = -6 }) } } }
$null = New-YapSession -AppPath $AppPath -Name headphones -Settings $settings -Ui @{ Width = 1100; Height = 820; Theme = $Theme }
function Read-Audio { (Send-YapRequest 'audio.getState').result }
function Read-Status { (Get-Id 'HeadphoneStatus').Current.Name }
function Save-Step([string]$Name) { if ($CapturePath) { $null = Save-YapCapture (Join-Path $CapturePath "$Name.png") } }
try {
    Start-YapApp
    Set-YapWindowSize 1100 820
    Invoke-Element (Get-Name 'Mic. Switch page')
    Switch-Toggle (Get-Name 'Headphones')
    $null = Get-Name 'Headphones. Switch page'
    # Not set up: a plain explanation and one action; no switch to flip yet.
    $null = Wait-Until { (Read-Status) -match 'spare virtual cable' } 'the set-up explanation'
    if (Find-Id 'HeadphoneEnabled') { throw 'The on/off switch shows before anything is set up' }
    $null = Get-Name 'Set up headphone EQ'
    # The footer stays: levels, play/stop and the stream status.
    foreach ($id in 'PlayButton', 'StreamStatus') {
        $part = Get-Id $id
        if ($part.Current.BoundingRectangle.IsEmpty) { throw "The footer's $id is hidden on the Headphones page" }
    }
    Save-Step 'wide-1-not-set-up'

    # Devices that cannot be found stand in for a cable and headphones.
    $null = Send-YapRequest 'headphones.configure' @{ enabled = $false; sourceDeviceId = 'yap-test-missing-cable'; outputDeviceId = 'yap-test-missing-phones'; gainDb = 0 }
    $null = Wait-Until { (Read-Status) -like 'Off.*' } 'the off state once devices are chosen'
    $null = Get-Id 'HeadphoneEnabled'
    Invoke-Element (Get-Id 'HeadphoneDevices')
    $null = Get-Id 'HeadphoneSource'
    $null = Get-Id 'HeadphoneOutput'
    $route = Get-Id 'HeadphoneRouteWindows'
    # Off here: the devices above were saved without it, as an older set-up would be.
    if ($route.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Current.ToggleState -ne 'On') { Switch-Toggle $route }
    Save-Step 'wide-2-devices'
    Invoke-Element (Get-Name 'Turn on')
    $null = Wait-Until { (Read-Audio).settings.headphones.enabled -and (Read-Audio).settings.headphones.routeWindowsOutput } 'headphone EQ to turn on'
    # The route cannot start: the card says why and what to do.
    $null = Wait-Until { (Read-Status) -match 'Plug it in, or choose another device' } 'the missing-device explanation'
    $null = Get-Name 'Change devices'
    if ((Read-Audio).settings.headphones.windowsOutputMoved) { throw 'The Windows output moved although the path never ran' }
    Save-Step 'wide-3-device-missing'

    # The chain: built-in effects, and a plain note about plugins.
    Set-Text (Open-YapEffectBrowser) 'Parametric EQ'
    $null = Get-Id 'HeadphonePluginNote'
    Save-Step 'wide-4-browser'
    Invoke-Element (Get-Name 'Add Parametric EQ')
    Invoke-Element (Get-Name 'Add Parametric EQ band')
    $null = Wait-Until { (Read-Audio).settings.headphones.chain.effects[0].bands.Count -eq 1 } 'first headphone EQ band'
    Save-Step 'wide-5-eq'
    Set-YapWindowSize 640 900
    Show-YapView 'Effects'
    $null = Get-Id 'HeadphoneStatus'
    Save-Step 'narrow-1-list'
    Show-YapView 'Editor'
    Invoke-Element (Get-Name 'Add Parametric EQ band')
    $null = Wait-Until { @((Read-Audio).settings.headphones.chain.effects[0].bands).Count -eq 2 } 'second headphone EQ band'
    Save-Step 'narrow-2-editor'
    Show-YapView 'Effects'
    Switch-Toggle (Get-Id 'ChainBypass')
    $null = Wait-Until { (Read-Audio).settings.headphones.chain.bypassed } 'headphone bypass'

    # Off from the card's switch.
    Switch-Toggle (Get-Id 'HeadphoneEnabled')
    $null = Wait-Until { -not (Read-Audio).settings.headphones.enabled } 'headphone EQ to turn off'
    $null = Wait-Until { (Read-Status) -like 'Off.*' } 'the off state'
    Save-Step 'narrow-3-off'

    # Back to the Mic page from the same switcher.
    Set-YapWindowSize 1100 820
    Invoke-Element (Get-Name 'Headphones. Switch page')
    $menuItem = [System.Windows.Automation.PropertyCondition]::new($Uia::ControlTypeProperty, [System.Windows.Automation.ControlType]::MenuItem)
    $micName = [System.Windows.Automation.PropertyCondition]::new($Uia::NameProperty, 'Mic')
    $condition = [System.Windows.Automation.AndCondition]::new((Get-YapSession).Filter, $menuItem, $micName)
    Switch-Toggle (Wait-Until { $Desktop.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition) } 'Mic menu item')
    $null = Get-Name 'Edit Gain 1'
    $saved = (Get-YapSavedSettings).audio
    if ($saved.chain.bypassed -or $saved.chain.effects.Count -ne 1 -or $saved.chain.effects[0].gainDb -ne -6) { throw 'The microphone chain changed' }
    if (!$saved.headphones.chain.bypassed -or $saved.headphones.chain.effects[0].bands.Count -ne 2) { throw 'The headphone chain was not saved' }
    Write-Host 'PASS headphone set-up guidance, missing-device explanation, plugin note, multi-band EQ, bypass, on/off and persistence in wide and narrow layouts; footer kept; microphone chain preserved.'
}
finally {
    try { $null = Send-YapRequest 'headphones.configure' @{ enabled = $false } -TimeoutSeconds 3 } catch { }
    Stop-YapApp
}
