<#
.SYNOPSIS
Isolated native regression checks for the current mixer, Settings and live VST3
editors. Replaces the old appearance/chain/interactions/layout/lifecycle/scales
scripts. Uses UI Automation only: no foreground keyboard or mouse injection.
PrintWindow captures only this session's app and embedded native editors.
.PARAMETER SkipPlugins
Run the built-in, responsive layout, appearance and restart checks without
requiring locally installed third-party plugins. The default also tests VST3.
#>
[CmdletBinding()]
param(
 [string]$AppPath='app/MicChain.App/bin/x64/Release/net10.0-windows10.0.26100.0/win-x64/yap.exe',
 [string[]]$Plugins=@(
  'C:/Program Files/Common Files/VST3/RC-20 Retro Color.vst3|01EFCDAB8291EBFA786C6E4178615243|RC-20 Retro Color|XLN Audio',
  'C:/Program Files/Common Files/VST3/Slate Digital/Fresh Air.vst3|F2A24CCD9800AC4900439BB9001CB96A|Fresh Air|Slate Digital',
  'C:/Program Files/Common Files/VST3/oeksound/soothe2_x64.vst3|01EFCDAB8291EBFA4F656B5353746842|soothe2|oeksound'),
 [string]$ResultsPath='bench/tmp/native-plugins.json',
 [string]$ScreenshotDirectory='bench/tmp/plugin-captures',
 [switch]$SkipPlugins,
 [switch]$SkipBuiltIns
)
$ErrorActionPreference='Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
$AppPath=[IO.Path]::GetFullPath($AppPath)
$ResultsPath=[IO.Path]::GetFullPath($ResultsPath)
$ScreenshotDirectory=[IO.Path]::GetFullPath($ScreenshotDirectory)
New-Item -ItemType Directory -Force (Split-Path $ResultsPath),$ScreenshotDirectory | Out-Null
$crashLog=Join-Path $env:LOCALAPPDATA 'MicChain/logs/ui-crash.log'
$crashLength=if(Test-Path $crashLog){(Get-Item $crashLog).Length}else{0}
$results=[ordered]@{capturedUtc=[DateTime]::UtcNow.ToString('o');appSha256=(Get-FileHash $AppPath).Hash;assemblySha256=(Get-FileHash (Join-Path (Split-Path $AppPath) 'yap.dll')).Hash;engineSha256=(Get-FileHash (Join-Path (Split-Path $AppPath) 'yap-engine.exe')).Hash;checks=[ordered]@{};captures=[ordered]@{};captureMethod='PrintWindow, off-screen isolated window';status='running'}
function Write-Report { $results | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $ResultsPath }
function Pass([string]$Name,$Detail=$true) {
 if($Detail -is [bool] -and -not $Detail){throw "Check failed: $Name"}
 $results.checks[$Name]=$Detail; Write-Host "PASS  $Name"; Write-Report
}
function Capture([string]$File) { $results.captures[$File]=Save-YapCapture (Join-Path $ScreenshotDirectory $File) }
function Assert-SafeRoute {
 $s=(Send-YapRequest 'audio.getState').result
 if(-not $s.settings.muted -or $s.settings.monitorEnabled){throw 'Test route must stay muted with monitoring off'}
}
function Assert-SavedEffect([int]$Index,[string]$Property,[double]$Expected) {
 # "band.<name>" reads the first band of a banded (parametric) EQ.
 $null=Wait-Until { $e=(Get-YapSavedSettings).audio.chain.effects[$Index]; $v=if($Property-like'band.*'){$e.bands[0].($Property.Substring(5))}else{$e.$Property}; [Math]::Abs($v-$Expected)-lt 0.01 } "effect $Index $Property = $Expected" 10
}
function Assert-Reachable([string[]]$Ids,[string]$Context) {
 foreach($id in $Ids){
  $e=Get-Id $id
  [object]$scroll=$null
  if($e.TryGetCurrentPattern([System.Windows.Automation.ScrollItemPattern]::Pattern,[ref]$scroll)){$scroll.ScrollIntoView();Invoke-Pump 400}
  # Page content scrolls vertically; keep horizontal bounds strict. Header and
  # transport are checked on both axes separately with Assert-WithinWindow.
  Assert-WithinWindow @($id) $Context -HorizontalOnly
 }
}
function Check-BuiltIns {
 $effects=@('gain','highPass','equalizer','gate','compressor','limiter')|ForEach-Object{@{kind=$_;enabled=$true}}
 $null=New-YapSession -AppPath $AppPath -Name mixer -Settings @{version=1;audio=@{enabled=$false;chain=@{bypassed=$false;effects=@($effects)}}} -Ui @{Width=1180;Height=760}
 try {
  Start-YapApp
  # Regression: resize across column breakpoints while the Settings cards are unloaded.
  foreach($size in @(@(900,760),@(2200,1100),@(1180,760),@(900,760))){Set-YapWindowSize $size[0] $size[1]}
  Invoke-Element (Get-Id 'SettingsButton')
  Assert-Reachable @('ThemeChoice','TintPresetChoice','ScaleChoice','EditorChoice') 'first Appearance open at 900x760'
  Pass 'Appearance cards survive resizing while Settings is hidden'
  Set-YapWindowSize 1600 940
  foreach($theme in 'Light','Dark','System'){Select-Choice 'ThemeChoice' $theme}
  Select-Choice 'ThemeChoice' 'Dark'
  foreach($background in 'Mica','Mica Alt','Acrylic','Gradient','Solid'){
   Select-Choice 'BackgroundChoice' $background
   if($background -ne 'Solid'){Select-Choice 'TintPresetChoice' 'Ice';Set-Range (Get-Id 'TintStrength') 45}
  }
  Select-Choice 'BackgroundChoice' 'Acrylic'
  Select-Choice 'DensityChoice' 'Comfortable'
  Select-Choice 'EditorChoice' 'Pop out'
  Select-Choice 'ScaleChoice' '125%'
  Stop-YapApp
  Start-YapApp
  $saved=Get-YapPreferences
  if($saved.Scale-ne125 -or $saved.Background-ne'Acrylic' -or $saved.Tint-ne'#5AA9E6' -or $saved.TintStrength-ne45 -or $saved.Density-ne'Comfortable' -or $saved.Editor-ne'Pop out'){throw 'Appearance preferences were lost across restart'}
  Pass 'themes, materials, tint, scale, density and editor preference persist across restart'
  Invoke-Element (Get-Id 'SettingsButton')
  Select-Choice 'ScaleChoice' 'Auto · system default'
  Select-Choice 'EditorChoice' 'Inline'
  Select-Choice 'DensityChoice' 'Compact'
  Select-Choice 'BackgroundChoice' 'Solid'
  Invoke-Element (Get-Id 'SettingsButton')
  Invoke-Element (Get-Name 'Start')
  $null=Wait-Until {(Send-YapRequest 'audio.getState').result.status -eq 'running'} 'muted audio' 20
  Assert-SafeRoute
  $cases=@(
   @{label='Gain';property='gainDb';field='Gain (dB)';value=-6},
   @{label='High-pass';property='frequencyHz';field='Frequency (Hz)';value=130},
   @{label='Parametric EQ';property='band.gainDb';field='Gain (dB)';value=4.5},
   @{label='Gate';property='thresholdDb';field='Threshold (dB)';value=-50},
   @{label='Compressor';property='ratio';field='Ratio';value=4},
   @{label='Limiter';property='ceilingDb';field='Sample ceiling (dB)';value=-2})
  for($i=0;$i-lt$cases.Count;$i++){
   $c=$cases[$i]
   Select-Element (Get-Name "Edit $($c.label) $($i+1)")
   Set-Range (Get-Name "$($c.label) $($c.field)") $c.value
   Assert-SavedEffect $i $c.property $c.value
   Switch-Toggle (Get-Name "$($c.label) enabled")
   if((Get-YapSavedSettings).audio.chain.effects[$i].enabled){throw 'Editor bypass did not reach the engine'}
   Switch-Toggle (Get-Name "$($c.label) enabled")
   Invoke-Element (Get-Name 'Pop out')
   $pop=Get-Name "yap · $($c.label)"
   if((Get-Range (Get-Name "$($c.label) $($c.field)" $pop))-ne$c.value){throw 'Pop out lost the effect value'}
   Invoke-Element (Get-Name 'Dock' $pop)
   Assert-SavedEffect $i $c.property $c.value
  }
  Pass 'all six built-in editors update the live engine and retain bypass and pop-out/Dock state'
  Select-Element (Get-Name 'Edit Parametric EQ 3')
  Set-Range (Get-Name 'Parametric EQ Frequency (Hz) slider') 0.5
  Assert-SavedEffect 2 'band.frequencyHz' 632
  Pass 'logarithmic EQ slider reaches the actual engine frequency'
  Invoke-YapRowAction 'Actions for Gain 1' 'Move down'
  $null=Wait-Until {(Get-YapSavedSettings).audio.chain.effects[1].kind-eq'gain'} 'reorder down'
  Switch-Toggle (Get-Name 'Enable Gain 2')
  if((Get-YapSavedSettings).audio.chain.effects[1].enabled){throw 'Row bypass did not reach the engine'}
  Switch-Toggle (Get-Name 'Enable Gain 2')
  Invoke-YapRowAction 'Actions for Gain 2' 'Move up'
  $null=Wait-Until {(Get-YapSavedSettings).audio.chain.effects[0].kind-eq'gain'} 'reorder up'
  Switch-Toggle (Get-Id 'ChainBypass')
  if(-not(Get-YapSavedSettings).audio.chain.bypassed){throw 'Chain bypass did not reach the engine'}
  Switch-Toggle (Get-Id 'ChainBypass')
  $null=Open-YapEffectBrowser
  Invoke-Element (Get-Name 'Add Gain')
  $null=Wait-Until {@((Get-YapSavedSettings).audio.chain.effects).Count-eq7} 'added effect'
  Invoke-YapRowAction 'Actions for Gain 7' 'Remove'
  $null=Wait-Until {@((Get-YapSavedSettings).audio.chain.effects).Count-eq6} 'removed effect'
  Pass 'reorder, per-row bypass, chain bypass and browser Add/Remove persist'
  foreach($scale in @('Auto · system default','125%','150%')){
   Set-YapWindowSize 1600 940
   Invoke-Element (Get-Id 'SettingsButton');Select-Element (Get-Id 'AppearanceTab');Select-Choice 'ScaleChoice' $scale;Invoke-Element (Get-Id 'SettingsButton')
   foreach($size in @(@(900,760),@(1180,760),@(1600,940),@(2200,1100))){
    Set-YapWindowSize $size[0] $size[1]
    $context="$($size[0])x$($size[1])-$scale"
    # Narrow effective widths (900 px at 125% and 150%) show one mixer view at a time.
    Show-YapView 'Effects'
    Select-Element (Get-Name 'Edit Compressor 5')
    Assert-WithinWindow @('SettingsButton','InputMeter','OutputMeter','MonitorButton','MuteButton','StartButton','StopButton','AddEffect') $context
    Show-YapView 'Editor'
    Assert-Reachable @('EffectResponsePlot') $context
    Show-YapView 'Routing'
    Assert-WithinWindow @('CaptureDevice','RenderDevice','PresetChoice') $context
    Show-YapView 'Effects'
    if($scale-eq'Auto · system default'){Capture "$context-mixer.png"}
    Invoke-Element (Get-Id 'SettingsButton')
    foreach($tab in 'AppearanceTab','AudioTab','PluginsTab','AboutButton'){
     Select-Element (Get-Id $tab)
     if($tab-eq'PluginsTab'){
      (Get-Name 'Plugin folders').GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand();Invoke-Pump 250
     }
     $ids=switch($tab){
      'AppearanceTab'{@('ThemeChoice','TintPresetChoice','ScaleChoice','EditorChoice')}
      'AudioTab'{@('CaptureChannel','GainDb','MonitorDevice','ApplyAudioSettings')}
      'PluginsTab'{@('ScanPluginsButton','PluginPaths')}
      'AboutButton'{@('CreatorName','AboutVersion')}
     }
     Assert-Reachable $ids "$context/$tab"
     if($tab-eq'PluginsTab'){
      (Get-Name 'Plugin folders').GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Collapse();Invoke-Pump 250
     }
     if($scale-eq'Auto · system default'){Capture "$context-$tab.png"}
    }
    Invoke-Element (Get-Id 'SettingsButton')
   }
   Pass "all pages and transport fit all four target sizes at $scale"
  }
  Assert-SafeRoute
  Invoke-Element (Get-Name 'Stop')
  $null=Wait-Until {(Send-YapRequest 'audio.getState').result.status-eq'stopped'} 'Stop'
  Pass 'muted Start/Stop lifecycle'
 } finally {Stop-YapApp}
}
try {
 if(-not $SkipBuiltIns){Check-BuiltIns}
 if(-not $SkipPlugins){
  if($Plugins.Count-lt3){throw 'Provide at least three installed VST3 plugin specifications'}
  $specs=$Plugins|ForEach-Object{$p=$_.Split('|');[pscustomobject]@{path=$p[0];classId=$p[1];name=$p[2];vendor=$p[3]}}
  $ids=@('uitestplugin0','uitestplugin1')
  $effects=@(@{kind='gain';enabled=$true;gainDb=-3},@{kind='compressor';enabled=$true;thresholdDb=-18})
  for($i=0;$i-lt2;$i++){$effects+=@{kind='plugin';enabled=$true;plugin=@{id=$ids[$i];path=$specs[$i].path;classId=$specs[$i].classId;name=$specs[$i].name;vendor=$specs[$i].vendor}}}
  $catalog=@($specs|ForEach-Object{@{path=$_.path;classId=$_.classId;name=$_.name;vendor=$_.vendor;subCategories='Fx|Dynamics'}})
  $null=New-YapSession -AppPath $AppPath -Name plugins -Settings @{version=1;audio=@{enabled=$false;chain=@{bypassed=$false;effects=$effects}}} -Ui @{Width=1600;Height=940;ChainWidth=340} -Catalog $catalog
  Start-YapApp
try {
 $hello=(Send-YapRequest 'engine.hello').result
 (Get-YapSession).EnginePid=[uint32]$hello.pid
 Pass 'engine reports VST3 hosting' ($hello.capabilities -contains 'plugins.vst3.v1')
 $null=Wait-Until { $s=(Send-YapRequest 'audio.getState').result; if(@($s.plugins|Where-Object loaded).Count-eq2){$s} } 'both plugins to load' 90
 Pass 'plugins loaded after isolated checks'

 Invoke-Element (Wait-Until { Find-Name 'Start' } 'the Start button')
 $state=Wait-Until { $s=(Send-YapRequest 'audio.getState').result; if($s.status-eq'running'){$s} } 'audio to run' 20
 Pass 'audio running through plugins' "$($state.streams.capture.deviceName) at $($state.streams.sampleRate) Hz, output muted"

 Select-Element (Wait-Until { Find-Name 'Edit Compressor 2' } 'the Compressor row')
 $null=Wait-Until { Find-Name 'Pop out' } 'the built-in editor pane'
 Invoke-Pump 1500
 Capture 'mixer-builtin.png'
 Pass 'built-in effect opens in the pane'

 $row=Find-Name "Edit $($specs[0].name) 3"
 Select-Element $row
 $embedded=Wait-Until { $e=Get-PluginEditors (Get-YapSession).Handle; if($e.Count-gt0){$e} } 'the embedded plugin editor' 20
 Pass 'plugin editor embedded in the pane' "child of the app window; $($embedded[0].title)"
 Capture 'mixer-plugin-embedded.png'

 Select-Element (Find-Name "Edit $($specs[1].name) 4")
 $second=Wait-Until { $e=Get-PluginEditors (Get-YapSession).Handle | Where-Object { $_.title -like "$($specs[1].name)*" }; if($e){$e} } "the $($specs[1].name) editor" 20
 $null=Wait-Until { (Get-PluginEditors (Get-YapSession).Handle).Count-eq1 } 'only the selected plugin to stay embedded' 10
 Pass 'switching effects swaps the embedded editor' $second.title
 Capture 'mixer-plugin-embedded-2.png'

 # yap's parameter list for the same plugin.
 Invoke-Element (Find-Name 'Show parameter list')
 $null=Wait-Until { (Get-PluginEditors (Get-YapSession).Handle).Count-eq0 } 'the embedded editor to make room' 10
 $parameters=(Send-YapRequest 'plugins.parameters' @{id=$ids[1]}).result.parameters
 $target=$parameters | Where-Object { $_.canAutomate -and -not $_.readOnly -and -not $_.hidden -and -not $_.bypass -and $_.stepCount -eq 0 -and $_.title -notlike 'MIDI*' } | Select-Object -First 1
 $slider=Wait-Until { Find-Name "$($target.title) parameter" } "the $($target.title) slider"
 $wanted=if($target.value -gt 0.5){0.25}else{0.75}
 $slider.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).SetValue($wanted)
 $actual=Wait-Until { $v=((Send-YapRequest 'plugins.parameters' @{id=$ids[1]}).result.parameters | Where-Object id -eq $target.id).value; if([Math]::Abs($v-$wanted)-lt0.01){$v} } 'the edit to reach the plugin' 10
 Pass 'parameter list edits the live plugin' "$($target.title): $($target.value) -> $actual"
 Capture 'mixer-plugin-parameters.png'
 Invoke-Element (Find-Name 'Show plugin view')
 $null=Wait-Until { (Get-PluginEditors (Get-YapSession).Handle).Count-eq1 } 'the plugin view to return' 15

 # The plugin's own separate window, and back.
 Invoke-Element (Find-Name 'Open plugin in its own window')
 $own=Wait-Until { $e=Get-PluginEditors ([IntPtr]::Zero); if($e.Count-gt0){$e} } 'the separate plugin window' 20
 $null=Wait-Until { (Get-PluginEditors (Get-YapSession).Handle).Count-eq0 } 'the embedded copy to close' 10
 Pass 'plugin opens in its own window' $own[0].title
 # Caption colors are set-only DWM attributes; verify the rendered frame.
 $captionPath=Save-YapCapture (Join-Path $ScreenshotDirectory 'plugin-pop-out.png') -WindowHandle $own[0].handle -IncludeFrame
 $captionBitmap=[Drawing.Bitmap]::new($captionPath)
 try {
  $caption=$captionBitmap.GetPixel([int]($captionBitmap.Width/2),20)
  if([Math]::Abs($caption.R-25)-gt4 -or [Math]::Abs($caption.G-27)-gt4 -or [Math]::Abs($caption.B-25)-gt4){throw "Plugin title bar did not match the dark window background: $caption"}
 } finally {$captionBitmap.Dispose()}
 Pass 'native plugin title bar matches the window background'
 $null=[YapUiNative]::PostMessage($own[0].handle,0x10,[IntPtr]::Zero,[IntPtr]::Zero)
 $null=Wait-Until { (Get-PluginEditors (Get-YapSession).Handle).Count-eq1 } 'the editor to return to the pane after its window closed' 20
 Pass 'closing the separate window returns the editor to the pane'

 # Effect browser.
 $search=Open-YapEffectBrowser
 $null=Wait-Until { (Get-PluginEditors (Get-YapSession).Handle).Count-eq0 } 'the embedded editor to hide under the browser' 10
 Pass 'embedded editor hides while the browser is open'
 $search.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue('so')
 Invoke-Pump 600
 Capture 'effect-browser.png'
 Invoke-Element (Wait-Until { Find-Name "Add plugin $($specs[2].name)" } 'the plugin in the browser')
 $state=Wait-Until { $s=(Send-YapRequest 'audio.getState').result; if(@($s.plugins|Where-Object loaded).Count-eq3){$s} } 'the added plugin to load' 90
 Pass 'browser adds a live plugin' $specs[2].name
 $null=Wait-Until { (Get-PluginEditors (Get-YapSession).Handle).Count-eq1 } 'the new plugin to show in the pane' 20
 Capture 'mixer-plugin-added.png'
 if ($state.pluginLatencySamples -gt 0) {
  $expectedLatency = '{0:0.##} ms plugin latency' -f ($state.pluginLatencySamples * 1000.0 / $state.streams.sampleRate)
  $null = Wait-Until {
   $label = Find-Id 'PluginChainLatency'
   $label -and $label.Current.Name -eq $expectedLatency
  } 'the mixer to show the reported chain latency' 10
  Pass 'mixer shows chain latency at the active sample rate' $expectedLatency
 } else {
  Pass 'mixer hides a zero chain latency' (-not (Find-Id 'PluginChainLatency'))
 }

 # Settings pages.
 Invoke-Element (Find-Name 'Open settings')
 $null=Wait-Until { (Get-PluginEditors (Get-YapSession).Handle).Count-eq0 } 'the embedded editor to hide behind Settings' 10
 Select-Element (Find-Id 'PluginsTab'); Capture 'settings-plugins.png'
 Select-Element (Find-Id 'AppearanceTab'); Capture 'settings-appearance.png'
 Select-Element (Find-Id 'AudioTab'); Capture 'settings-audio.png'
 Select-Element (Find-Id 'AboutButton'); Capture 'settings-about.png'
 Pass 'settings pages captured'
 Invoke-Element (Find-Name 'Return to mixer')
 $null=Wait-Until { (Get-PluginEditors (Get-YapSession).Handle).Count-eq1 } 'the editor to return with the mixer' 10

 Set-YapWindowSize 900 760; Capture 'mixer-narrow.png'
 Set-YapWindowSize 2200 1100; Capture 'mixer-ultrawide.png'
 Pass 'narrow and wide layouts captured'

 $saved=Wait-Until { $j=Get-YapSavedSettings; $p=($j.audio.chain.effects | Where-Object { $_.plugin.id -eq $ids[0] }).plugin; if($p.state){$p} } 'plugin state in settings' 10
 Pass 'plugin state persisted' "$($saved.state.Length) base64 characters"
 if((Send-YapRequest 'audio.getState').result.status -ne 'running'){throw 'Audio stopped unexpectedly'}
 Assert-SafeRoute
 Pass 'audio still running and muted at the end'
}
  finally { Stop-YapApp }
 }
 if((Test-Path $crashLog) -and (Get-Item $crashLog).Length-ne$crashLength){throw 'A new UI exception was logged'}
 Pass 'no new UI exceptions or unexpected app exits'
 $results.status='passed'
} catch {
 $results.status='failed';$results.failure=$_.Exception.Message
 throw
} finally {Write-Report}
'NATIVE MIXER AND PLUGIN CHECKS PASSED'
