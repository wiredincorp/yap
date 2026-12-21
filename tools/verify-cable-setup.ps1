<#
.SYNOPSIS
    Checks the "Use yap in other apps" card (Settings > Audio) against the
    virtual cable installed on this machine, in an isolated session.

.DESCRIPTION
    With a usable cable: the card offers one step, that step routes yap to the
    cable unmuted and running, the card then names the microphone for other
    apps, and its Unmute and Start repairs work. The test engine's output gain
    is -60 dB, so what it briefly sends into the cable is inaudible to anything
    listening there.

    With no cable, or one that is turned off in Windows, only the offered step
    is checked: this script never changes Windows sound settings.

    First, in a session of its own, the mixer notice that leads to the card is
    checked against stand-in cable endpoints (YAP_UI_TEST_CABLE_ENDPOINTS), so
    it does not depend on this machine's devices and reads or changes no real
    endpoint: the notice appears while no cable is routed, its Set up button
    opens the card, and it disappears once yap's Output is set to the cable.
    That session never starts audio.

    Then, against two stand-in cables: the virtual microphone menu (the
    footer's output button; the Routing view's pill in narrow windows) marks
    the cable in use and switches to the other in one click, the card's "Other
    cables" list does the same, and the menu's "Off" returns the
    Output to the device used before the cable. The output button names the
    cable it sends to, and its menu also lists the output devices: choosing
    one while a cable is in use turns the virtual microphone off. Routing starts audio on the
    stand-in device, which does not exist, so nothing is played; the script
    stops it again each time.

.PARAMETER NoticeOnly
    Checks only the stand-in parts (notice and switching). The rest of the
    script sends the isolated test engine's output (-60 dB) to the real cable
    and resets that cable's Windows levels to 0 dB if they differ.

.EXAMPLE
    ./tools/verify-cable-setup.ps1 -AppPath app/bin/x64/Release/net10.0-windows10.0.26100.0/win-x64/yap.exe
#>
param(
    [Parameter(Mandatory)][string]$AppPath,
    [string]$OutDir = 'bench/tmp/cable-setup',
    [switch]$NoticeOnly
)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
$seed = @{version=1;audio=@{enabled=$false;gainDb=-60;chain=@{bypassed=$false;effects=@()}}}
$checks = [Collections.Generic.List[string]]::new()
function Pass([string]$Text) { $checks.Add($Text); Write-Host "PASS $Text" }
function Text([string]$Id) { (Get-Id $Id).Current.Name }
function State { (Send-YapRequest 'audio.getState').result }
function Show-CardControls([string[]]$Ids, [string[]]$Names = @()) {
    # Settings is one column, so the card sits below the audio controls: scroll
    # Settings > Audio until every listed control is above the window's bottom.
    $pageScroll = (Get-Id 'AudioScroll').GetCurrentPattern([System.Windows.Automation.ScrollPattern]::Pattern)
    for ($step = 0; $step -lt 60; $step++) {
        $bottom = (Get-YapSession).Window.Current.BoundingRectangle.Bottom
        $hidden = @(@($Ids | ForEach-Object { Find-Id $_ }) + @($Names | ForEach-Object { Find-Name $_ }) |
            Where-Object { -not $_ -or $_.Current.BoundingRectangle.IsEmpty -or $_.Current.BoundingRectangle.Bottom -gt $bottom - 1 })
        if ($hidden.Count -eq 0 -or $pageScroll.Current.VerticalScrollPercent -ge 100) { return }
        $pageScroll.Scroll([System.Windows.Automation.ScrollAmount]::NoAmount, [System.Windows.Automation.ScrollAmount]::SmallIncrement); Invoke-Pump 200
    }
}

function Open-PassedChecks {
    # When every check passes the card folds them into "All checks passed (n/n)".
    $expander = Wait-Until { Find-Id 'CablePassedChecks' } 'the passed checks' 10
    $expand = $expander.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern)
    if ($expand.Current.ExpandCollapseState -ne 'Expanded') { $expand.Expand(); Invoke-Pump 300 }
}

function Wait-Summary([string]$Prefix) {
    try {
        $null = Wait-Until { (Find-Id 'CableSummary') -and (Text 'CableSummary').StartsWith($Prefix) } "the card to say '$Prefix…' (it says '$(Text 'CableSummary')')" 20
    } catch {
        # Name what needs attention: each failing check is a fix button named "Fix: what is wrong".
        Show-CardControls @('CableSummary') @()
        $null = Save-YapCapture (Join-Path $OutDir 'summary-failure.png')
        $fixes = @((Get-YapSession).Window.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition) | ForEach-Object { $_.Current.Name } | Where-Object { $_ -match '^[A-Z][^:]{2,30}: ' })
        if ($fixes) { Write-Host "Needs attention: $($fixes -join ' | ')" }
        throw
    }
}

# --- The mixer notice, against stand-in endpoints --------------------------
$session = New-YapSession -AppPath $AppPath -Name cable-notice -Ui @{Width=1180;Height=760} -Settings $seed
$standIn = Join-Path $session.Profile 'stand-in-cable.json'
$playbackId = 'yap-ui-test-stand-in-cable-playback'
ConvertTo-Json @(
    @{id=$playbackId;name='Line (yap Test Virtual Cable)';playback=$true;enabled=$true;sampleRate=48000;channels=2},
    @{id='yap-ui-test-stand-in-cable-recording';name='Line (yap Test Virtual Cable)';playback=$false;enabled=$true;sampleRate=48000;channels=2}
) | Set-Content $standIn
try {
    Start-YapApp -Environment @{YAP_UI_TEST_CABLE_ENDPOINTS=$standIn}
    Set-YapWindowSize 1180 760
    $null = Wait-Until { Find-Id 'CableHint' } 'the cable notice on the mixer' 20
    $null = Get-Name 'Other apps cannot hear yap yet'
    Assert-WithinWindow @('CableHint') '1180x760 mixer notice' -Names @('Set up a virtual microphone')
    $null = Save-YapCapture (Join-Path $OutDir 'notice.png')
    Pass 'With a cable installed but not routed, the mixer says other apps cannot hear yap yet'

    Invoke-Element (Get-Name 'Set up a virtual microphone')
    Wait-Summary 'yap Test Virtual Cable can carry'
    if ((Text 'CablePrimary') -ne 'Connect to other apps') { throw "The card opened from the notice offers '$(Text 'CablePrimary')'" }
    if (-not (Find-Name 'Return to mixer')) { throw 'Set up did not open Settings' }
    Assert-WithinWindow @('CableSummary','CablePrimary') '1180x760 card opened from the notice'
    $null = Save-YapCapture (Join-Path $OutDir 'notice-card.png')
    Pass 'Set up on the notice opens Settings > Audio at the card, which offers the stand-in cable'

    Invoke-Element (Get-Name 'Cable setup options')
    $null = Wait-Until { Find-Name 'Install Steam audio driver' } 'the setup options dialog' 10
    $null = Get-Name 'Check for Steam microphone'
    $null = Get-Name 'Get VB-CABLE'
    $null = Get-Name 'Steam Remote Play help'
    Invoke-Element (Get-Name 'Done')
    $null = Wait-Until { -not (Find-Name 'Install Steam audio driver') } 'the setup options dialog to close' 10
    Pass 'Setup options show Steam, VB-CABLE and Steam Remote Play help'

    Switch-YapSettings
    $null = Wait-Until { Find-Id 'CableHint' } 'the notice to remain while the cable is not routed' 10
    # What a user does by hand in the Audio card: Output = the cable's playback side. Audio stays stopped.
    $null = Send-YapRequest 'audio.configure' @{ renderDeviceId = $playbackId }
    $null = Wait-Until { -not (Find-Id 'CableHint') } 'the notice to disappear once yap sends to the cable' 20
    if (Find-Name 'Set up a virtual microphone') { throw 'The notice''s Set up button is still shown after routing' }
    $state = State
    if ($state.status -ne 'stopped') { throw "The notice check started audio ($($state.status))" }
    $null = Save-YapCapture (Join-Path $OutDir 'notice-routed.png')
    Switch-YapSettings
    Wait-Summary 'yap is sending to yap Test Virtual Cable'
    Pass 'Once yap''s Output is the cable the notice disappears, and the card reports the route'
} finally { Stop-YapApp }

# --- Switching cables from the mixer and the card, against stand-ins ------
function Find-CableMenuItem([string]$Name) {
    $condition = [System.Windows.Automation.AndCondition]::new((Get-YapSession).Filter,
        [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty, $Name),
        [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::MenuItem))
    $Desktop.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
}
function Get-CableMenuButton {
    # Narrow windows: the virtual mic pill in the Routing view. Wide windows:
    # the footer's virtual mic pill. Both open the same virtual microphone menu.
    $pill = Find-Id 'CableSwitch'
    if ($pill -and -not $pill.Current.BoundingRectangle.IsEmpty) { return $pill }
    Get-Id 'VirtualMicStatus'
}
function Open-CableMenu([string[]]$Expect = @('Virtual microphone off'), [string]$ButtonId) {
    # A light-dismiss menu on the off-screen test window can close as it opens
    # when another desktop window activates; opening it again is harmless.
    # The button toggles the menu, so it is pressed only while the menu is closed.
    # -ButtonId opens another footer pill's menu, such as the output's (StreamStatus).
    for ($attempt = 0; $attempt -lt 5; $attempt++) {
        if (-not (Find-CableMenuItem $Expect[0])) {
            $button = if ($ButtonId) { Get-Id $ButtonId } else { Get-CableMenuButton }
            try { Invoke-Element $button } catch [System.Management.Automation.MethodInvocationException] { Invoke-Pump 600; continue }
        }
        $deadline = [DateTime]::UtcNow.AddSeconds(3)
        while ([DateTime]::UtcNow -lt $deadline) {
            if (@($Expect | Where-Object { -not (Find-CableMenuItem $_) }).Count -eq 0) { return }
            Invoke-Pump 150
        }
    }
    throw "The footer menu did not stay open with: $($Expect -join ', ')"
}
function Get-CableMenuItem([string]$Name, [string]$ButtonId) {
    for ($attempt = 0; $attempt -lt 3; $attempt++) {
        if ($item = Find-CableMenuItem $Name) { return $item }
        Open-CableMenu @($Name) -ButtonId $ButtonId
    }
    throw "menu item '$Name' did not appear"
}
function Test-Checked($Item) {
    [object]$toggle = $null
    $Item.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$toggle) -and $toggle.Current.ToggleState -eq 'On'
}
function Invoke-CableMenuItem([string]$Name, [string]$ButtonId) {
    $item = Get-CableMenuItem $Name $ButtonId
    [object]$pattern = $null
    # Radio items toggle rather than invoke; both raise the item's Click.
    if ($item.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) { $pattern.Invoke() }
    else { $item.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle() }
    Invoke-Pump 400
}
function Wait-Output([string]$Id, [string]$What) {
    $null = Wait-Until { (State).settings.renderDeviceId -eq $Id } "yap's Output to be $What (it is '$((State).settings.renderDeviceId)')" 20
    # Routing starts audio on the stand-in device, which does not exist; stop it again.
    $null = Send-YapRequest 'audio.stop'
}
$cableA = 'yap-ui-test-cable-a-playback'; $cableB = 'yap-ui-test-cable-b-playback'; $headphones = 'yap-ui-test-headphones'
$switchSeed = @{version=1;audio=@{enabled=$false;gainDb=-60;renderDeviceId=$cableA;chain=@{bypassed=$false;effects=@()}}}
$session = New-YapSession -AppPath $AppPath -Name cable-switch -Ui @{Width=1180;Height=760} -Settings $switchSeed
$standIn = Join-Path $session.Profile 'stand-in-cables.json'
ConvertTo-Json @(
    @{id=$cableA;name='Line (yap Test Virtual Cable A)';playback=$true;enabled=$true;sampleRate=48000;channels=2},
    @{id='yap-ui-test-cable-a-recording';name='Line (yap Test Virtual Cable A)';playback=$false;enabled=$true;sampleRate=48000;channels=2},
    @{id=$cableB;name='Line (yap Test Virtual Cable B)';playback=$true;enabled=$true;sampleRate=48000;channels=2},
    @{id='yap-ui-test-cable-b-recording';name='Line (yap Test Virtual Cable B)';playback=$false;enabled=$true;sampleRate=48000;channels=2}
) | Set-Content $standIn
try {
    Start-YapApp -Environment @{YAP_UI_TEST_CABLE_ENDPOINTS=$standIn}
    Set-YapWindowSize 1180 760
    # Wide windows: footer pills for the virtual mic and the output; no separate Output picker.
    Assert-WithinWindow @('MicStatus', 'VirtualMicStatus', 'StreamStatus') '1180x760 mixer switcher'
    if ((Find-Id 'RenderDevice') -and -not (Find-Id 'RenderDevice').Current.BoundingRectangle.IsEmpty) { throw 'The footer still shows a separate Output picker' }
    $null = Wait-Until { (Get-Id 'VirtualMicStatus').Current.Name -like 'yap Test Virtual Cable A:*' } 'the virtual mic pill to name cable A' 10
    Open-CableMenu @('yap Test Virtual Cable A', 'yap Test Virtual Cable B')
    if (-not (Test-Checked (Get-CableMenuItem 'yap Test Virtual Cable A'))) { throw 'The switcher does not mark the cable in use' }
    if (Test-Checked (Get-CableMenuItem 'yap Test Virtual Cable B')) { throw 'The switcher marks a cable that is not in use' }
    $null = Save-YapCapture (Join-Path $OutDir 'switch-menu.png')
    Invoke-CableMenuItem 'yap Test Virtual Cable B'
    Wait-Output $cableB 'cable B'
    if ((State).settings.muted) { throw 'Switching cables left yap muted' }
    Pass 'The mixer''s switcher marks the cable in use, and one click switches yap to another cable, unmuted'
    Set-YapWindowSize 420 700
    # A 420 px window shows routing in its own Routing view, with the virtual mic pill.
    Show-YapView 'Routing'
    Assert-WithinWindow @('CableSwitch','RenderDevice') '420x700 mixer switcher'
    $null = Wait-Until { (Get-Id 'CableSwitch').Current.Name -like '*yap Test Virtual Cable B*' } 'the pill to name cable B' 10
    $null = Save-YapCapture (Join-Path $OutDir 'switch-narrow.png')
    Show-YapView 'Effects'
    Set-YapWindowSize 1180 760
    Pass 'The switcher stays beside Output in a 420 px wide window'

    Switch-YapSettings
    Select-Element (Get-Id 'AudioTab')
    Invoke-Element (Get-Name 'Switch to this: yap Test Virtual Cable A')
    Wait-Output $cableA 'cable A'
    Wait-Summary 'yap is sending to yap Test Virtual Cable A'
    $null = Get-Name 'Switch to this: yap Test Virtual Cable B'
    $null = Save-YapCapture (Join-Path $OutDir 'switch-card.png')
    Pass 'The card lists the other cable, and its Switch to this button switches yap there'

    # With the interface unplugged, the cable's own microphone can end up as yap's Input.
    $null = Send-YapRequest 'audio.configure' @{ captureDeviceId = 'yap-ui-test-cable-a-recording' }
    $choose = Get-Name 'Choose input: yap''s Input is Line (yap Test Virtual Cable A), the cable it sends to, so it would hear itself'
    $null = Save-YapCapture (Join-Path $OutDir 'self-loop.png')
    Invoke-Element $choose
    $null = Wait-Until { -not (Find-Name 'Return to mixer') } 'Choose input to return to the mixer' 10
    # Wide windows: Choose input opens the footer's microphone menu. Choosing
    # the device already in use only closes it.
    $null = Wait-Until { Find-CableMenuItem 'Input settings…' } 'the microphone menu to open' 10
    $menuItems = [System.Windows.Automation.AndCondition]::new((Get-YapSession).Filter,
        [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::MenuItem))
    $current = @($Desktop.FindAll([System.Windows.Automation.TreeScope]::Descendants, $menuItems)) | Where-Object { $_.Current.Name -like 'Microphone: *' -and (Test-Checked $_) } | Select-Object -First 1
    if (-not $current) { throw 'The microphone menu does not mark the input in use' }
    Invoke-CableMenuItem $current.Current.Name 'MicStatus'
    $null = Send-YapRequest 'audio.configure' @{ captureDeviceId = $null }
    Pass 'Listening to the cable yap sends to is reported, and Choose input opens the microphone menu'

    # From a real output: the switcher remembers it, and Stop goes back there.
    $null = Send-YapRequest 'audio.configure' @{ renderDeviceId = $headphones }
    $null = Wait-Until { (State).settings.renderDeviceId -eq $headphones } 'yap''s Output to be the headphones' 10
    Invoke-Pump 500
    Open-CableMenu
    if (-not (Test-Checked (Get-CableMenuItem 'Virtual microphone off'))) { throw 'The switcher does not say that no cable is in use' }
    Invoke-CableMenuItem 'yap Test Virtual Cable B'
    Wait-Output $cableB 'cable B'
    if ((Get-YapPreferences).OutputBeforeCable -ne $headphones) { throw "The output before the cable was not remembered: '$((Get-YapPreferences).OutputBeforeCable)'" }
    Open-CableMenu
    Invoke-CableMenuItem 'Virtual microphone off'
    Wait-Output $headphones 'the previous output'
    Pass 'Turning the virtual microphone off returns yap''s Output to the device it used before the cable'

    # The output pill: where you hear yap. While a cable carries the output that is the monitor;
    # otherwise its menu lists the output devices. Cables are the virtual mic pill's choices.
    Open-CableMenu
    Invoke-CableMenuItem 'yap Test Virtual Cable B'
    Wait-Output $cableB 'cable B'
    Open-CableMenu @('Monitor: Windows default') -ButtonId 'StreamStatus'
    if (Find-CableMenuItem 'Output: Windows default') { throw 'The output menu offers output devices while a cable carries the output' }
    if (Find-CableMenuItem 'yap Test Virtual Cable B') { throw 'The output menu repeats the virtual mic pill''s cables' }
    Invoke-CableMenuItem 'Monitor: Windows default' 'StreamStatus'
    Open-CableMenu
    Invoke-CableMenuItem 'Virtual microphone off'
    Wait-Output $headphones 'the previous output'
    Open-CableMenu @('Output: Windows default') -ButtonId 'StreamStatus'
    Invoke-CableMenuItem 'Output: Windows default' 'StreamStatus'
    $null = Wait-Until { $null -eq (State).settings.renderDeviceId } "yap's Output to be Windows default (it is '$((State).settings.renderDeviceId)')" 20
    Invoke-Pump 500
    Open-CableMenu @('Output: Windows default') -ButtonId 'StreamStatus'
    if (-not (Test-Checked (Get-CableMenuItem 'Output: Windows default' 'StreamStatus'))) { throw 'The chosen output device is not checked' }
    $null = Save-YapCapture (Join-Path $OutDir 'output-menu.png')
    Invoke-CableMenuItem 'Output: Windows default' 'StreamStatus'
    Pass 'The output pill''s menu chooses the monitor while a cable carries the output, and the output device otherwise'
} finally { Stop-YapApp }

if ($NoticeOnly) {
    New-Item -ItemType Directory -Force $OutDir | Out-Null
    @{checkedUtc=[DateTime]::UtcNow.ToString('o');appPath=[IO.Path]::GetFullPath($AppPath);cable='stand-in only';checks=@($checks)} |
        ConvertTo-Json -Depth 4 | Set-Content (Join-Path $OutDir 'results.json')
    return
}

# --- The card, against this machine's real cable ---------------------------
$null = New-YapSession -AppPath $AppPath -Name cable -Ui @{Width=1180;Height=760} -Settings $seed
try {
    Start-YapApp
    Set-YapWindowSize 1180 760
    if (Find-Name 'Set up a virtual microphone') { throw 'The first-run notice appeared in a UI test session' }
    Switch-YapSettings
    Select-Element (Get-Id 'AudioTab')
    $null = Wait-Until { (Find-Id 'CableSummary') -and (Text 'CableSummary') -notlike 'Looking for*' } 'the card to finish looking at Windows' 20
    # Settings is one column: the audio controls come first, the card below them.
    Assert-WithinWindow @('MonitorDevice','RefreshDevicesButton') '1180x760 Audio settings'
    Show-CardControls @('CableSummary','CablePrimary')
    Assert-WithinWindow @('CableSummary','CablePrimary') '1180x760 before setup'
    $null = Save-YapCapture (Join-Path $OutDir 'before.png')
    $summary = Text 'CableSummary'; $primary = Text 'CablePrimary'
    $stage = 'none'

    if ($primary -eq 'Set up a cable') {
        if ($summary -notlike 'A virtual cable gives*') { throw "Without a cable the card says '$summary'" }
        Pass 'No cable installed: the card explains why one is needed and links to one'
    }
    elseif ($primary -eq 'Turn on and use this cable') {
        $stage = 'turned off'
        Pass "A turned-off cable is found and offered in one step: $summary"
    }
    else {
        $stage = 'usable'
        if ($primary -ne 'Connect to other apps') { throw "A usable cable offers '$primary'" }
        if ($summary -notlike '*Your own microphone stays selected as yap''s Input.') { throw "The card does not say the input is kept: $summary" }
        Pass "A usable cable is found: $summary"

        # Windows default input may be the cable's own microphone (an unplugged
        # interface leaves nothing else), and yap would hear itself. Use a real one.
        $microphones = @((Send-YapRequest 'devices.list').result.devices |
            Where-Object { $_.flow -eq 'capture' -and $_.name -notmatch 'Steam Streaming|VB-Audio|Virtual' })
        if ($microphones.Count -eq 0) {
            $stage = 'usable, no microphone'
            Write-Host 'SKIP Routing to the real cable: no microphone other than a virtual cable is connected'
        }
    }
    if ($stage -eq 'usable') {
        $null = Send-YapRequest 'audio.configure' @{ captureDeviceId = $microphones[0].id }
        $inputBefore = (State).settings.captureDeviceId
        Invoke-Element (Get-Id 'CablePrimary')
        Wait-Summary 'Connected to'
        $state = State
        $microphone = Text 'CableMicrophone'
        $devices = (Send-YapRequest 'devices.list').result.devices
        if ($state.status -ne 'running' -or $state.settings.muted) { throw "After setup yap is $($state.status), muted=$($state.settings.muted)" }
        if ($state.settings.gainDb -ne -60) { throw "Setup changed the output gain to $($state.settings.gainDb) dB" }
        if ($state.settings.captureDeviceId -ne $inputBefore) { throw 'Setup changed the input device' }
        if ($state.settings.monitorDeviceId -eq $state.settings.renderDeviceId) { throw 'Monitor was left on the cable, where the user cannot hear it' }
        if (-not ($devices | Where-Object { $_.flow -eq 'capture' -and $_.name -eq $microphone })) { throw "'$microphone' is not a recording device Windows lists" }
        if (-not ($devices | Where-Object { $_.flow -eq 'render' -and $_.id -eq $state.settings.renderDeviceId })) { throw 'yap was routed to a device Windows does not list' }
        Open-PassedChecks
        Show-CardControls @('CableSummary','CableMicrophone') @('Copy microphone name','yap is unmuted')
        Assert-WithinWindow @('CableSummary','CableMicrophone') '1180x760 after setup' -Names @('Copy microphone name','yap is unmuted')
        $null = Save-YapCapture (Join-Path $OutDir 'working.png')
        Pass "One step routes yap to '$($state.streams.render.deviceName)', unmuted and running, and names '$microphone' for other apps"

        $null = Send-YapRequest 'audio.configure' @{ muted = $true }
        Wait-Summary 'yap is sending to'
        Invoke-Element (Get-Name 'Unmute: yap is muted, so other apps hear silence')
        Wait-Summary 'Connected to'
        if ((State).settings.muted) { throw 'Unmute on the card left yap muted' }
        Pass 'Muting is reported on the card and its Unmute repairs it'

        $null = Send-YapRequest 'audio.stop'
        Wait-Summary 'yap is sending to'
        Invoke-Element (Get-Name 'Start: Audio is stopped')
        Wait-Summary 'Connected to'
        if ((State).status -ne 'running') { throw 'Start on the card did not start audio' }
        Pass 'Stopped audio is reported on the card and its Start repairs it'

        Set-YapWindowSize 420 700
        # Cards stack at this width, so the card starts below the fold.
        (Get-Name 'Copy microphone name').GetCurrentPattern([System.Windows.Automation.ScrollItemPattern]::Pattern).ScrollIntoView(); Invoke-Pump 500
        Open-PassedChecks
        Show-CardControls @('CableMicrophone') @('Copy microphone name','yap is unmuted')
        Assert-WithinWindow @('CableMicrophone') '420x700' -Names @('Copy microphone name','yap is unmuted') -HorizontalOnly
        $null = Save-YapCapture (Join-Path $OutDir 'working-narrow.png')
        Pass 'The card fits a 420 px wide window'
    }
    New-Item -ItemType Directory -Force $OutDir | Out-Null
    @{checkedUtc=[DateTime]::UtcNow.ToString('o');appPath=[IO.Path]::GetFullPath($AppPath);cable=$stage;summary=$summary;checks=@($checks)} |
        ConvertTo-Json -Depth 4 | Set-Content (Join-Path $OutDir 'results.json')
} finally { Stop-YapApp }
