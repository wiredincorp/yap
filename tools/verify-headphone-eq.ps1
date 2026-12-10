param([Parameter(Mandatory)][string]$AppPath, [string]$CapturePath, [ValidateSet('Dark', 'Light')][string]$Theme = 'Dark')

# Walks the Headphones page as a first-time user: find it, read what it needs,
# set it up, see a failure explained, edit the chain in wide and narrow
# windows, turn it off, and come back to an untouched Mic chain. The footer's
# headphone EQ button follows along: it shows on the Headphones page and, in
# wide windows, wherever headphone EQ is on, and its menu turns it on and off.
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
function Footer-Shown { $e = Find-Id 'FooterHeadphones'; $e -and -not $e.Current.BoundingRectangle.IsEmpty }
function Footer-Name { (Get-Id 'FooterHeadphones').Current.Name }
function Invoke-FooterHeadphoneToggle {
    # Off-screen light-dismiss menus can close as they open: reopen until the item is there, then invoke it once.
    $condition = [System.Windows.Automation.AndCondition]::new((Get-YapSession).Filter,
        [System.Windows.Automation.PropertyCondition]::new($Uia::NameProperty, 'Headphone EQ'),
        [System.Windows.Automation.PropertyCondition]::new($Uia::ControlTypeProperty, [System.Windows.Automation.ControlType]::MenuItem))
    for ($attempt = 0; $attempt -lt 5; $attempt++) {
        $item = $Desktop.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
        if (-not $item) {
            try { Invoke-Element (Get-Id 'FooterHeadphones') } catch [System.Management.Automation.MethodInvocationException] { Invoke-Pump 600; continue }
            try { $item = Wait-Until { $Desktop.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition) } 'the footer headphone EQ menu' 3 } catch { continue }
        }
        Switch-Toggle $item
        return
    }
    throw 'The footer headphone EQ menu did not stay open'
}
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
    # The footer stays: levels, play/stop and the output, with headphone EQ beside them.
    foreach ($id in 'PlayButton', 'StreamStatus', 'FooterHeadphones') {
        $part = Get-Id $id
        if ($part.Current.BoundingRectangle.IsEmpty) { throw "The footer's $id is hidden on the Headphones page" }
    }
    if ((Footer-Name) -ne 'Set up headphone EQ') { throw "The footer's headphone EQ button says '$(Footer-Name)' before set-up" }
    Assert-WithinWindow @('StreamStatus', 'FooterHeadphones', 'PlayButton') '1100x820 Headphones footer'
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
    $null = Wait-Until { (Footer-Name) -eq 'Headphone EQ not working' } 'the footer to say headphone EQ is not working'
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
    # Narrow windows: headphone EQ takes the presets' row on its page.
    Assert-WithinWindow @('FooterHeadphones', 'PlayButton') '640x900 Headphones footer'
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
    $null = Wait-Until { (Footer-Name) -eq 'Headphone EQ off' } 'the footer to say headphone EQ is off'
    Save-Step 'narrow-3-off'

    # On again from the footer's menu.
    Set-YapWindowSize 1100 820
    Invoke-FooterHeadphoneToggle
    $null = Wait-Until { (Read-Audio).settings.headphones.enabled } 'the footer menu to turn headphone EQ on'

    # Back to the Mic page from the same switcher.
    Invoke-Element (Get-Name 'Headphones. Switch page')
    $menuItem = [System.Windows.Automation.PropertyCondition]::new($Uia::ControlTypeProperty, [System.Windows.Automation.ControlType]::MenuItem)
    $micName = [System.Windows.Automation.PropertyCondition]::new($Uia::NameProperty, 'Mic')
    $condition = [System.Windows.Automation.AndCondition]::new((Get-YapSession).Filter, $menuItem, $micName)
    Switch-Toggle (Wait-Until { $Desktop.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition) } 'Mic menu item')
    $null = Get-Name 'Edit Gain 1'
    # Wide windows keep headphone EQ in the footer while it is on, and drop it once it is off.
    $null = Wait-Until { Footer-Shown } 'the footer to keep headphone EQ on the Mic page while it is on'
    Assert-WithinWindow @('CaptureDevice', 'StreamStatus', 'FooterHeadphones', 'PlayButton') '1100x820 Mic footer with headphone EQ'
    Save-Step 'wide-6-mic-footer'
    Invoke-FooterHeadphoneToggle
    $null = Wait-Until { -not (Read-Audio).settings.headphones.enabled } 'the footer menu to turn headphone EQ off'
    $null = Wait-Until { -not (Footer-Shown) } 'the footer to drop headphone EQ once it is off'
    $saved = (Get-YapSavedSettings).audio
    if ($saved.chain.bypassed -or $saved.chain.effects.Count -ne 1 -or $saved.chain.effects[0].gainDb -ne -6) { throw 'The microphone chain changed' }
    if (!$saved.headphones.chain.bypassed -or $saved.headphones.chain.effects[0].bands.Count -ne 2) { throw 'The headphone chain was not saved' }
    Write-Host 'PASS headphone set-up guidance, missing-device explanation, plugin note, multi-band EQ, bypass, on/off and persistence in wide and narrow layouts; footer kept, its headphone EQ button follows the state and its menu turns it on and off; microphone chain preserved.'
}
finally {
    try { $null = Send-YapRequest 'headphones.configure' @{ enabled = $false } -TimeoutSeconds 3 } catch { }
    Stop-YapApp
}
