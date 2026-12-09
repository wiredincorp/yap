param([Parameter(Mandatory)][string]$AppPath)

$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
$settings = @{ version = 1; audio = @{ enabled = $false; chain = @{ bypassed = $false; effects = @(@{ kind = 'gain'; gainDb = -6 }) } } }
$null = New-YapSession -AppPath $AppPath -Name headphones -Settings $settings -Ui @{ Width = 1100; Height = 820 }
function Read-Audio { (Send-YapRequest 'audio.getState').result }
try {
    Start-YapApp
    Set-YapWindowSize 1100 820
    Invoke-Element (Get-Name 'Effects. Switch page')
    Switch-Toggle (Get-Name 'Headphones')
    $null = Get-Name 'Headphones. Switch page'
    Invoke-Element (Get-Name 'Headphone routing')
    $null = Get-Id 'HeadphoneSource'
    $null = Get-Id 'HeadphoneOutput'
    # No endpoints selected. Turning it on must explain what the route needs.
    Switch-Toggle (Get-Id 'HeadphoneEnabled')
    Invoke-Element (Get-Id 'ApplyHeadphoneRouting')
    $null = Wait-Until { (Read-Audio).headphones.status -eq 'recovering' } 'headphone routing to apply'
    Set-Text (Open-YapEffectBrowser) 'Parametric EQ'
    Invoke-Element (Get-Name 'Add Parametric EQ')
    Invoke-Element (Get-Name 'Add Parametric EQ band')
    $null = Wait-Until { (Read-Audio).settings.headphones.chain.effects[0].bands.Count -eq 1 } 'first headphone EQ band'
    Set-YapWindowSize 640 900
    Show-YapView 'Editor'
    Invoke-Element (Get-Name 'Add Parametric EQ band')
    $null = Wait-Until { @((Read-Audio).settings.headphones.chain.effects[0].bands).Count -eq 2 } 'second headphone EQ band'
    Show-YapView 'Effects'
    Switch-Toggle (Get-Id 'ChainBypass')
    $null = Wait-Until { (Read-Audio).settings.headphones.chain.bypassed } 'headphone bypass'
    $devices = @((Send-YapRequest 'devices.list').result.devices | Where-Object flow -eq 'render' | Select-Object -First 2)
    if ($devices.Count -eq 2) {
        Invoke-Element (Get-Name 'Headphone routing')
        Switch-Toggle (Get-Id 'HeadphoneEnabled')
        Select-Choice 'HeadphoneSource' $devices[0].name
        Select-Choice 'HeadphoneOutput' $devices[1].name
        Invoke-Element (Get-Id 'ApplyHeadphoneRouting')
        $null = Wait-Until {
            $audio = Read-Audio
            $audio.headphones.status -eq 'stopped' -and $audio.settings.headphones.sourceDeviceId -eq $devices[0].id -and $audio.settings.headphones.outputDeviceId -eq $devices[1].id
        } 'the two playback endpoints to be saved with headphone processing off'
    }
    Invoke-Element (Get-Name 'Headphones. Switch page')
    $menuItem = [System.Windows.Automation.PropertyCondition]::new($Uia::ControlTypeProperty, [System.Windows.Automation.ControlType]::MenuItem)
    $effectsName = [System.Windows.Automation.PropertyCondition]::new($Uia::NameProperty, 'Effects')
    $condition = [System.Windows.Automation.AndCondition]::new((Get-YapSession).Filter, $menuItem, $effectsName)
    Switch-Toggle (Wait-Until { $Desktop.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition) } 'Effects menu item')
    $null = Get-Name 'Edit Gain 1'
    $saved = (Get-YapSavedSettings).audio
    if ($saved.chain.bypassed -or $saved.chain.effects.Count -ne 1 -or $saved.chain.effects[0].gainDb -ne -6) { throw 'The microphone chain changed' }
    if (!$saved.headphones.chain.bypassed -or $saved.headphones.chain.effects[0].bands.Count -ne 2) { throw 'The headphone chain was not saved' }
    Write-Host 'PASS headphone routing, multi-band EQ, bypass and persistence in wide and narrow layouts; microphone chain preserved.'
}
finally {
    try { $null = Send-YapRequest 'headphones.configure' @{ enabled = $false } -TimeoutSeconds 3 } catch { }
    Stop-YapApp
}
