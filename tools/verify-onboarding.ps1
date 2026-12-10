<#
.SYNOPSIS
    Walks the first-run setup guide in isolated sessions and captures every step
    in dark and light, wide and narrow windows, and at 150 % interface scale.

.DESCRIPTION
    Each session is a fresh profile (see YapUiTest.psm1) whose ui.json marks the
    guide as not yet seen, so it opens at start as on a new install. Step 3 runs
    against a stand-in virtual cable (YAP_UI_TEST_CABLE_ENDPOINTS), so no real
    Windows endpoint is read or changed, and the script never routes to it.

    Nothing is audible: the seeded output is muted with a -60 dB gain, the mic
    test therefore runs muted, and the guide's "Hear yourself" switch (the
    monitor) is never turned on. The script drives controls through UI
    Automation only and renders the off-screen test window itself, so the
    user's desktop, keyboard and mouse are left alone.

    Checked in every session: the guide opens by itself; the mic test starts
    audio and keeps it muted; choosing a built-in preset loads its chain;
    Done closes the guide, stops the test it started and leaves mute as it
    was; ui.json records the guide as seen. Then, once: the guide reopens from
    the yap menu and Skip closes it, and an existing user's ui.json (no
    SetupGuideSeen key) does not open it.

.EXAMPLE
    ./tools/verify-onboarding.ps1 -AppPath app/MicChain.App/bin/x64/Release/net10.0-windows10.0.26100.0/win-x64/yap.exe
#>
param(
    [Parameter(Mandatory)][string]$AppPath,
    [string]$OutDir = 'bench/tmp/onboarding'
)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
$checks = [Collections.Generic.List[string]]::new()
function Pass([string]$Text) { $checks.Add($Text); Write-Host "PASS $Text" }
function State { (Send-YapRequest 'audio.getState').result }
function Shown([string]$Id) { $e = Find-Id $Id; $e -and -not $e.Current.BoundingRectangle.IsEmpty }
function Title { (Get-Id 'SetupGuideTitle').Current.Name }
function Next { Invoke-Element (Get-Id 'SetupGuideNext'); Invoke-Pump 500 }

$playback = 'yap-ui-test-onboarding-cable-playback'
$standIn = Join-Path ([IO.Path]::GetTempPath()) "yap-onboarding-cable-$([Guid]::NewGuid().ToString('N')).json"
@(
    @{id=$playback;name='Line (yap Test Virtual Cable)';playback=$true;enabled=$true;sampleRate=48000;channels=2},
    @{id='yap-ui-test-onboarding-cable-recording';name='Line (yap Test Virtual Cable)';playback=$false;enabled=$true;sampleRate=48000;channels=2}
) | ConvertTo-Json | Set-Content $standIn
$seed = { @{version=1;audio=@{enabled=$false;gainDb=-60;chain=@{bypassed=$false;effects=@()}}} }
$OutDir = [IO.Path]::GetFullPath($OutDir)
New-Item -ItemType Directory -Force $OutDir | Out-Null

# Logical sizes; the narrow one is the app's minimum window width.
$runs = @(
    @{ Name = 'dark-wide';    Theme = 'Dark';  Width = 1180; Height = 800; Scale = 0 },
    @{ Name = 'dark-narrow';  Theme = 'Dark';  Width = 360;  Height = 760; Scale = 0 },
    @{ Name = 'light-wide';   Theme = 'Light'; Width = 1180; Height = 800; Scale = 0 },
    @{ Name = 'light-narrow'; Theme = 'Light'; Width = 360;  Height = 760; Scale = 0 },
    @{ Name = 'dark-150';     Theme = 'Dark';  Width = 760;  Height = 820; Scale = 150 }
)
$titles = 'Welcome to yap', 'Your microphone', 'Let other apps hear yap', 'Pick a starting sound', "You're set"
try {
    foreach ($run in $runs) {
        $ui = @{ SetupGuideSeen = $false; Theme = $run.Theme; Width = $run.Width; Height = $run.Height; Scale = $run.Scale }
        $null = New-YapSession -AppPath $AppPath -Name "onboarding-$($run.Name)" -Settings (& $seed) -Ui $ui
        try {
            Start-YapApp -Environment @{ YAP_UI_TEST_CABLE_ENDPOINTS = $standIn }
            $dpi = (Get-ClientSize).Dpi / 96.0
            # The frame's invisible resize borders are about 16 px wider than the client.
            Set-YapWindowSize ([int]($run.Width * $dpi + 16)) ([int]($run.Height * $dpi + 8))
            $null = Wait-Until { Shown 'SetupGuide' } 'the setup guide to open by itself' 15
            $null = Wait-Until { (Find-Id 'SetupEngineStatus').Current.Name -like '*ready*' } 'the engine to be ready in the guide' 15
            if ((Title) -ne $titles[0]) { throw "The guide opened at '$(Title)'" }
            Save-YapCapture (Join-Path $OutDir "$($run.Name)-1-welcome.png") | Out-Null

            Next
            if ((Title) -ne $titles[1]) { throw "Step 2 is '$(Title)'" }
            $test = Get-Id 'SetupMicTest'
            if ($test.Current.IsEnabled) {
                Invoke-Element $test
                $null = Wait-Until { $s = State; $s.settings.enabled -and $s.status -eq 'running' } 'the mic test to start' 15
                $s = State
                if (-not $s.settings.muted) { throw 'The mic test is not muted' }
                Invoke-Pump 1500
                Pass "$($run.Name): the mic test started audio, muted"
            } else { Write-Host "NOTE $($run.Name): the mic test is unavailable (no microphone?)" }
            Save-YapCapture (Join-Path $OutDir "$($run.Name)-2-microphone.png") | Out-Null

            Next
            if ((Title) -ne $titles[2]) { throw "Step 3 is '$(Title)'" }
            $null = Wait-Until { (Find-Id 'CableSummary').Current.Name -like '*yap Test Virtual Cable*' } 'the cable card to find the stand-in cable' 10
            Save-YapCapture (Join-Path $OutDir "$($run.Name)-3-other-apps.png") | Out-Null

            Next
            if ((Title) -ne $titles[3]) { throw "Step 4 is '$(Title)'" }
            # SetupPreset0 is Start fresh, an empty chain; Clean voice is next.
            Select-Element (Get-Id 'SetupPreset1')
            $null = Wait-Until { @((State).settings.chain.effects).Count -eq 4 } 'Clean voice to load' 10
            if ((Get-Id 'SetupListen').GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Current.ToggleState -ne 'Off') { throw 'Hear yourself is on' }
            if ((State).settings.monitorEnabled) { throw 'Monitoring is on' }
            Pass "$($run.Name): a built-in preset loads from the guide; monitoring stays off"
            Save-YapCapture (Join-Path $OutDir "$($run.Name)-4-sound.png") | Out-Null

            Next
            if ((Title) -ne $titles[4]) { throw "Step 5 is '$(Title)'" }
            if ((Get-Id 'SetupSummarySound').Current.Name -ne 'Clean voice') { throw "The summary names '$((Get-Id 'SetupSummarySound').Current.Name)'" }
            Save-YapCapture (Join-Path $OutDir "$($run.Name)-5-done.png") | Out-Null

            Next
            $null = Wait-Until { -not (Shown 'SetupGuide') } 'Done to close the guide' 10
            $null = Wait-Until { -not (State).settings.enabled } 'the mic test to stop' 10
            if (-not (State).settings.muted) { throw 'Mute changed although the guide did not turn it on' }
            Pass "$($run.Name): Done closes the guide, stops its mic test and leaves mute as it was"
            Save-YapCapture (Join-Path $OutDir "$($run.Name)-6-after.png") | Out-Null

            if ($run.Name -eq 'dark-wide') {
                Invoke-Element (Get-Id 'LogoMenuButton')
                Invoke-MenuItem 'Setup guide'
                $null = Wait-Until { Shown 'SetupGuide' } 'the yap menu to reopen the guide' 10
                if ((Title) -ne $titles[0]) { throw "The reopened guide starts at '$(Title)'" }
                Invoke-Element (Get-Id 'SetupGuideSkip')
                $null = Wait-Until { -not (Shown 'SetupGuide') } 'Skip to close the guide' 10
                Pass 'the yap menu reopens the guide at the start, and Skip closes it'
            }
        }
        finally { Stop-YapApp }
        if ((Get-YapPreferences).SetupGuideSeen -ne $true) { throw "$($run.Name): ui.json does not record the guide as seen" }
        Pass "$($run.Name): ui.json records the guide as seen"
    }

    # An existing user: ui.json from before the guide, without its key.
    $null = New-YapSession -AppPath $AppPath -Name 'onboarding-existing' -Settings (& $seed) -Ui @{ Theme = 'Dark'; Width = 1180; Height = 800 }
    try {
        Start-YapApp
        Invoke-Pump 2500
        if (Shown 'SetupGuide') { throw 'The guide opened for an existing user' }
        Pass 'an existing ui.json without the key does not open the guide'
    }
    finally { Stop-YapApp }
}
finally { Remove-Item $standIn -ErrorAction SilentlyContinue }
Write-Host "`n$($checks.Count) checks passed. Captures: $OutDir"
