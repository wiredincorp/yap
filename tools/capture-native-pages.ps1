<#
.SYNOPSIS
Capture the mixer, native editor, browser and all Settings pages at the four
review sizes, in an isolated muted session. Requires the three locally installed
plugins listed below; they are never redistributed. No input is injected.
#>
param([Parameter(Mandatory)][string]$AppPath,[Parameter(Mandatory)][string]$OutDir,[string[]]$Sizes=@('900x760','1180x760','1600x940','2200x1100'))
$ErrorActionPreference='Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
$specs=@(
 @{path='C:/Program Files/Common Files/VST3/RC-20 Retro Color.vst3';classId='01EFCDAB8291EBFA786C6E4178615243';name='RC-20 Retro Color';vendor='XLN Audio'},
 @{path='C:/Program Files/Common Files/VST3/Slate Digital/Fresh Air.vst3';classId='F2A24CCD9800AC4900439BB9001CB96A';name='Fresh Air';vendor='Slate Digital'},
 @{path='C:/Program Files/Common Files/VST3/oeksound/soothe2_x64.vst3';classId='01EFCDAB8291EBFA4F656B5353746842';name='soothe2';vendor='oeksound'})
$effects=@(@{kind='gain';enabled=$true;gainDb=-3},@{kind='compressor';enabled=$true;thresholdDb=-18},
 @{kind='plugin';enabled=$true;plugin=($specs[0]+@{id='uitestplugin0'})},@{kind='plugin';enabled=$true;plugin=($specs[1]+@{id='uitestplugin1'})})
$catalog=$specs|ForEach-Object{$_+@{subCategories='Fx|Dynamics'}}
$null=New-YapSession -AppPath $AppPath -Name capture -Settings @{version=1;audio=@{enabled=$false;chain=@{bypassed=$false;effects=$effects}}} -Ui @{Width=1180;Height=760;ChainWidth=340} -Catalog $catalog
try {
 Start-YapApp
 $manifest=[ordered]@{capturedUtc=[DateTime]::UtcNow.ToString('o');assemblySha256=(Get-FileHash ([IO.Path]::ChangeExtension([IO.Path]::GetFullPath($AppPath),'.dll'))).Hash;dpi=(Get-ClientSize).Dpi;windowSizes=$Sizes;outputMuted=$true;monitoring=$false;captureMethod='PrintWindow'}
 $null=Wait-Until { $s=(Send-YapRequest 'audio.getState').result; if(@($s.plugins|Where-Object loaded).Count-eq2){$s} } 'plugins' 90
 Invoke-Element (Get-Name 'Start')
 $null=Wait-Until { (Send-YapRequest 'audio.getState').result.status -eq 'running' } 'audio' 20
 foreach($size in $Sizes){
  $w,$h=$size.Split('x')|ForEach-Object{[int]$_}
  Set-YapWindowSize $w $h
  Select-Element (Get-Name 'Edit Compressor 2'); Invoke-Pump 800
  $null=Save-YapCapture (Join-Path $OutDir "$size-mixer-builtin.png")
  Select-Element (Get-Name 'Edit RC-20 Retro Color 3')
  $null=Wait-Until { (Get-PluginEditors (Get-YapSession).Handle).Count -gt 0 } 'embedded editor' 20; Invoke-Pump 1500
  $null=Save-YapCapture (Join-Path $OutDir "$size-mixer-plugin.png")
  $null=Open-YapEffectBrowser; Invoke-Pump 600
  $null=Save-YapCapture (Join-Path $OutDir "$size-effect-browser.png")
  # Close the flyout without key input: add a gain, then remove it again.
  if (-not (Find-Name 'Add Gain')) { $null=Open-YapEffectBrowser }
  Invoke-Element (Get-Name 'Add Gain'); Invoke-Pump 600
  Invoke-YapRowAction 'Actions for Gain 5' 'Remove'; Invoke-Pump 600
  Invoke-Element (Get-Id 'SettingsButton')
  foreach($tab in 'AppearanceTab','AudioTab','PluginsTab','AboutButton'){
   Select-Element (Get-Id $tab); Invoke-Pump 500
   $null=Save-YapCapture (Join-Path $OutDir "$size-settings-$tab.png")
  }
  Invoke-Element (Get-Id 'SettingsButton')
 }
 $manifest | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $OutDir 'manifest.json')
 'CAPTURED'
} finally { Stop-YapApp }
