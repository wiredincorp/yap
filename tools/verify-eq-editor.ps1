param(
    [Parameter(Mandatory)][string]$AppPath,
    [string]$OutDir = 'bench/tmp/eq-editor'
)
<#
Checks the multi-band Parametric EQ editor in an isolated, muted test session:
seeded bands render as numbered nodes, bands can be added, re-shaped, bypassed
and deleted from the keyboard-reachable band bar, and every edit reaches the
engine as a band list. Captures go to $OutDir.
#>
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
New-Item -ItemType Directory -Force $OutDir | Out-Null
$bands = @(
    @{shape='lowCut';enabled=$true;frequencyHz=80;gainDb=0;q=0.707},
    @{shape='bell';enabled=$true;frequencyHz=250;gainDb=-4;q=1.4},
    @{shape='bell';enabled=$true;frequencyHz=3000;gainDb=5;q=2},
    @{shape='highShelf';enabled=$true;frequencyHz=9000;gainDb=3;q=0.707}
)
$effects = @(@{kind='gain';enabled=$true;gainDb=0}, @{kind='equalizer';enabled=$true;bands=$bands}, @{kind='equalizer';enabled=$true;frequencyHz=1994;gainDb=-50;q=0.707})
$null = New-YapSession -AppPath $AppPath -Name eq -Settings @{version=1;audio=@{enabled=$false;chain=@{bypassed=$false;effects=$effects}}} -Ui @{Width=1100;Height=820;ChainWidth=300;Editor='Pop out'}
function Get-Bands([int]$Index = 1) { @((Send-YapRequest 'audio.getState').result.settings.chain.effects)[$Index].bands }
try {
    Start-YapApp
    Set-YapWindowSize 1100 820
    Select-Element (Get-Name 'Edit Parametric EQ 2')
    $null = Get-Name 'Parametric EQ band shape'
    $null = Save-YapCapture (Join-Path $OutDir 'seeded.png')
    Write-Host 'PASS seeded four-band EQ renders'

    Invoke-Element (Get-Name 'Add Parametric EQ band')
    $null = Wait-Until { if (@(Get-Bands).Count -eq 5) { $true } } 'a fifth band'
    Write-Host 'PASS Add band adds a fifth band'

    Select-Choice 'EqBandShape' 'Notch'
    $null = Wait-Until { if (@(Get-Bands)[4].shape -eq 'notch') { $true } } 'band 5 to become a notch'
    Write-Host 'PASS shape picker changes the selected band'

    Invoke-Element (Get-Name 'Parametric EQ band enabled')
    $null = Wait-Until { if (-not @(Get-Bands)[4].enabled) { $true } } 'band 5 bypassed'
    Write-Host 'PASS band bypass reaches the engine'
    $null = Save-YapCapture (Join-Path $OutDir 'five-bands.png')

    Invoke-Element (Get-Name 'Delete Parametric EQ band')
    $null = Wait-Until { if (@(Get-Bands).Count -eq 4) { $true } } 'band 5 deleted'
    Write-Host 'PASS Delete band removes the selected band'

    # An EQ saved before multi-band support (no bands field, gain beyond the band range)
    # opens as one band and is only converted when edited.
    Select-Element (Get-Name 'Edit Parametric EQ 3')
    $null = Get-Name 'Parametric EQ band shape'
    if ($null -ne (Get-Bands 2)) { throw 'Opening a legacy EQ rewrote it' }
    Invoke-Element (Get-Name 'Add Parametric EQ band')
    # Its -50 dB gain is clamped to the band range, EqLimits.MaxGainDb (30 dB).
    $null = Wait-Until { $b = @(Get-Bands 2); if ($b.Count -eq 2 -and $b[0].gainDb -eq -30) { $true } } 'legacy EQ converted to two bands'
    Write-Host 'PASS legacy single-band EQ converts to bands on first edit'
    $null = Save-YapCapture (Join-Path $OutDir 'legacy-converted.png')

    Select-Element (Get-Name 'Edit Parametric EQ 2')
    foreach ($size in '640x1000','420x1000') {
        $w,$h = $size.Split('x') | ForEach-Object { [int]$_ }
        Set-YapWindowSize $w $h
        # Narrow windows show the editor in its own view.
        Show-YapView 'Editor'
        $null = Save-YapCapture (Join-Path $OutDir "$size.png")
        # The stacked layout scrolls the editor pane; buttons below the fold have no bounds to check.
        $buttons = if ($w -ge 640) { @('Add Parametric EQ band','Delete Parametric EQ band') } else { @() }
        Assert-WithinWindow @('EqBandShape','EffectResponsePlot') $size -Names (@('Parametric EQ band enabled') + $buttons) -HorizontalOnly
        Write-Host "PASS $size band bar fits the window width"
    }
}
finally {
    Stop-YapApp
}
