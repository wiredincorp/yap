# Offscreen navigation and layout regression checks. No audio or keyboard input.
param([Parameter(Mandatory)][string]$AppPath, [string]$OutDir = 'bench/tmp/workspaces', [ValidateSet(100,150)][int]$Scale = 100, [switch]$WithPads)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
$null = New-Item -ItemType Directory -Force $OutDir
$settings = @{ version = 1; audio = @{ enabled = $false; chain = @{ bypassed = $false; effects = @() } } }
$session = New-YapSession -AppPath $AppPath -Name workspaces -Settings $settings -Ui @{ SetupGuideSeen = $true; Theme = 'Dark'; Scale = $Scale }
if ($WithPads) {
    # A tenth of a second of silence per pad. No sound is triggered by this test.
    $folder = Join-Path $session.Profile 'MicChain/Soundboard'
    $null = New-Item -ItemType Directory -Force $folder
    $header = [Convert]::FromBase64String('UklGRmQGAABXQVZFZm10IBAAAAABAAEAQB8AAIA+AAACABAAZGF0YUAGAAA=')
    $sounds = foreach ($index in 1..19) {
        $file = "pad-$index.wav"
        [IO.File]::WriteAllBytes((Join-Path $folder $file), [byte[]]($header + [byte[]]::new(1600)))
        @{ id = "pad-$index"; name = "Sound $index"; file = $file; durationMs = 100 }
    }
    @{ sounds = $sounds; volume = 1 } | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $folder 'soundboard.json')
}
$sections = 'SectionEffects','SectionHeadphones','SectionMixer','SectionSoundboard'
function Selected([string]$Id) {
    (Get-Id $Id).GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Current.IsSelected
}
function Show-ChannelControl([string]$Name) {
    $scroll = (Get-Id 'ChannelScroll').GetCurrentPattern([System.Windows.Automation.ScrollPattern]::Pattern)
    # Sample overlapping viewports. A fixed number of small steps can fall
    # short when the app list or the scaled stack of controls grows.
    $step = [Math]::Max(1, [Math]::Floor($scroll.Current.VerticalViewSize / 2))
    for ($percent = 0; ; $percent = [Math]::Min(100, $percent + $step)) {
        if ($scroll.Current.VerticallyScrollable) { $scroll.SetScrollPercent(-1, $percent); Invoke-Pump 300 }
        $control = Get-Name $Name
        $bounds = $control.Current.BoundingRectangle
        if (-not $bounds.IsEmpty -and $bounds.Height -ge (28 * $Scale / 100)) { return $control }
        if ($percent -eq 100 -or -not $scroll.Current.VerticallyScrollable) { break }
    }
    throw "$Name could not be reached by scrolling Mixer"
}
# The visible fader and both engine levels, so a failure names the lost edit.
function Wait-SoundboardMix([int]$Fader, [int]$Listeners, [int]$Monitor, [string]$Step) {
    $want = "fader $Fader, listeners $Listeners, monitor $Monitor"
    $deadline = [DateTime]::UtcNow.AddSeconds(5)
    do {
        $sound = (Send-YapRequest 'channels.list').result.channels | Where-Object id -eq 'soundboard'
        $found = "fader $(Get-Range (Get-Id 'Fader-soundboard')), listeners $([Math]::Round($sound.stream * 100)), monitor $([Math]::Round($sound.monitor * 100))"
        if ($found -eq $want) { return }
        Invoke-Pump 100
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Wrong levels after $Step`: expected $want, found $found"
}
function Check-Section([string]$Id) {
    if (-not (Selected $Id)) { throw "Section did not switch to $Id" }
    if (Find-Id 'MixerPageSwitcher' $session.Window) { throw 'A duplicate heading menu is still present' }
    if ($Id -in 'SectionMixer','SectionSoundboard') {
        $tab = Find-Id 'EditorTab' $session.Window
        if ($tab -and -not $tab.Current.BoundingRectangle.IsEmpty) { throw "Stray editor tab on $Id" }
    }
    $null = Save-YapCapture (Join-Path $OutDir "$Id-$width-$Scale.png")
}
try {
    Start-YapApp
    # A saved app that cannot capture anything. No real app is selected.
    $null = Send-YapRequest 'apps.set' @{ exe = 'yap-test-music.exe'; name = 'Test Music'; enabled = $false; gain = 0.8 }
    $sizes = if ($Scale -eq 150) { @(420, 600, 360, 760) } else { @(1196, 798, 376, 798) }
    for ($i = 0; $i -lt $sizes.Count; $i += 2) {
        $width = $sizes[$i]
        Set-YapWindowSize $width $sizes[$i+1]
        Assert-WithinWindow ($sections + @('SearchCommands','PlayButton')) "sections at $width and $Scale%"
        $previous = $null
        foreach ($id in $sections) {
            $bounds = (Get-Id $id).Current.BoundingRectangle
            if ($previous -and ($bounds.Left -lt $previous.Right - 1 -or $bounds.Top -ne $previous.Top)) {
                throw "Sections overlap or wrap at $id"
            }
            $previous = $bounds
            Select-Element (Get-Id $id)
            Check-Section $id
            if ($id -eq 'SectionHeadphones') {
                Assert-WithinWindow @('HeadphoneDevices','AddEffect') "headphone setup at $width"
            }
            if ($id -eq 'SectionSoundboard') {
                if ($WithPads) {
                    Assert-WithinWindow @('AddSounds') "populated Soundboard at $width" -Names @('Soundboard volume','Stop all sounds')
                } else { Assert-WithinWindow @('AddFirstSound') "empty Soundboard at $width" }
            }
            if ($id -ne 'SectionMixer') { continue }
            foreach ($old in 'MixerApps','MixerChannels') {
                if (Find-Id $old $session.Window) { throw "Duplicate Mixer navigation $old" }
            }
            Assert-WithinWindow @('MixOthers','MixMonitor','ChooseApps') "mixer controls at $width"
            $null = Get-Id 'Fader-soundboard'
            if (Find-Id 'Fader-apps' $session.Window) { throw 'Empty default app group shown' }
            Invoke-Element (Get-Id 'ChooseApps')
            $null = Get-Name 'Share apps'
            Switch-Toggle (Show-ChannelControl 'Send Test Music into your mic')
            $gain = if ($i -eq 0) { 65 } else { 75 }
            Set-Range (Show-ChannelControl 'Test Music volume in your mic') $gain
            $null = Wait-Until {
                $app = (Send-YapRequest 'apps.list').result.apps | Where-Object exe -eq 'yap-test-music.exe'
                $app.enabled -and [Math]::Abs($app.gain * 100 - $gain) -lt 0.01
            } 'shared app volume' 5
            Invoke-Element (Get-Id 'ChooseApps')
            $null = Get-Id 'Fader-apps'
            Set-Text (Get-Id 'Exact-apps') '38'
            Set-Text (Get-Id 'Exact-soundboard') '62'
            Select-Element (Get-Id 'MixMonitor')
            $null = Wait-Until {
                $apps = (Send-YapRequest 'channels.list').result.channels | Where-Object id -eq 'apps'
                [Math]::Round($apps.stream * 100) -eq 38
            } 'shared app fader at 38 percent' 5
            Set-Range (Get-Id 'Fader-soundboard') 27
            $null = Wait-Until {
                $sound = (Send-YapRequest 'channels.list').result.channels | Where-Object id -eq 'soundboard'
                [Math]::Round($sound.monitor * 100) -eq 27
            } 'monitor fader at 27 percent' 5
            Invoke-Element (Get-Id 'Raise-soundboard')
            Wait-SoundboardMix 28 62 28 'one-point monitor step'
            Invoke-Element (Get-Id 'Silence-soundboard')
            Wait-SoundboardMix 0 62 0 'monitor silence'
            Invoke-Element (Get-Id 'Silence-soundboard')
            Wait-SoundboardMix 28 62 28 'monitor restore'
            Select-Element (Get-Id 'MixOthers')
            Wait-SoundboardMix 62 62 28 'return to listeners'
            Invoke-Element (Get-Id 'Lower-soundboard')
            Wait-SoundboardMix 61 61 28 'one-point listener step'
            $null = Save-YapCapture (Join-Path $OutDir "Shared-$width-$Scale.png")
            Write-Host "PASS exact percentage, one-point adjustment, silence and independent mixes at $width"
            $advanced = (Get-Id 'MixerAdvanced').GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern)
            $advanced.Expand()
            Invoke-Pump 400
            $null = Show-ChannelControl 'Add app group'
            $null = Show-ChannelControl 'Add mix'
            $null = Save-YapCapture (Join-Path $OutDir "Advanced-$width-$Scale.png")
            $advanced.Collapse()
            Invoke-Pump 400
            Select-Element (Get-Id 'SectionHeadphones')
            Select-Element (Get-Id 'SectionMixer')
            $shared = Get-Range (Get-Id 'Fader-apps')
            if ($shared -ne 38) { throw "Expected shared app level 38 on return, found $shared" }
            Invoke-Element (Get-Id 'ChooseApps')
            if ((Get-Range (Get-Name 'Test Music volume in your mic')) -ne $gain) { throw 'Mixer lost per-app volume' }
            Switch-Toggle (Show-ChannelControl 'Send Test Music into your mic')
            $null = Send-YapRequest 'channels.set' @{id='apps';stream=1.0}
            Invoke-Element (Get-Id 'ChooseApps')
            $null = Wait-Until { -not (Find-Id 'Fader-apps' $session.Window) } 'unused group to disappear' 5
            Write-Host "PASS app selection, volume, advanced controls and persistence at $width"
            Invoke-Element (Get-Id 'SourceOptions-soundboard')
            Invoke-Element (Show-ChannelControl 'Effects on Soundboard')
            Assert-WithinWindow @('ChannelEffectsBack','AddEffect') "channel editor at $width"
            Invoke-Element (Get-Id 'ChannelEffectsBack')
            $null = Get-Id 'Fader-soundboard'
            if (-not (Selected 'SectionMixer')) { throw 'Channel editor did not return to Mixer' }
            Invoke-Element (Get-Id 'SourceOptions-soundboard')
            $scroll = (Get-Id 'ChannelScroll').GetCurrentPattern([System.Windows.Automation.ScrollPattern]::Pattern)
            if ($scroll.Current.VerticallyScrollable) { $scroll.SetScrollPercent(-1, 0); Invoke-Pump 300 }
        }
    }
    # The title bar stays interactive while the palette is open.
    Invoke-Element (Get-Id 'SearchCommands')
    $null = Get-Name 'Results'
    Select-Element (Get-Id 'SectionEffects')
    if (Find-Name 'Results' $session.Window) { throw 'Search remained open over the new section' }
    Invoke-Element (Get-Id 'MicOverview')
    $null = Get-Name 'Check my level'
    if (-not (Selected 'EditorTab')) { throw 'Mic overview did not open the editor' }
    Select-Element (Get-Id 'SectionSoundboard')
    Select-Element (Get-Id 'SectionEffects')
    if (-not (Selected 'EditorTab')) { throw 'Mic section lost its last tab' }
    Show-YapView 'Routing'
    Select-Element (Get-Id 'SectionHeadphones')
    if (-not (Selected 'EffectsTab')) { throw 'Mic routing leaked into Headphones' }
    Select-Element (Get-Id 'SectionEffects')
    if (-not (Selected 'RoutingTab')) { throw 'Mic routing was not restored' }
    $state = (Send-YapRequest 'audio.getState').result.settings
    if ($state.enabled -or -not $state.muted -or $state.chain.effects.Count) { throw 'Switching changed audio' }
    Write-Host 'PASS section switching, compact tab memory and unchanged audio'
}
finally { Stop-YapApp }
