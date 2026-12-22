<#
Capture the current desktop surfaces with the same isolated profile and silent
sample pads. No real microphone, playback route or Windows session is changed.
#>
param(
    [Parameter(Mandatory)][string]$AppPath,
    [string]$OutDir = 'bench/tmp/redesign',
    [ValidateSet('Dark','Light')][string]$Theme = 'Dark',
    [int]$Width = 1280,
    [int]$Height = 800
)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
$folder = New-Item -ItemType Directory -Force -Path (Join-Path $OutDir "$Theme-$Width")
$bands = @(
    @{shape='lowCut';enabled=$true;frequencyHz=80;gainDb=0;q=0.707},
    @{shape='bell';enabled=$true;frequencyHz=250;gainDb=-4;q=1.4},
    @{shape='bell';enabled=$true;frequencyHz=3000;gainDb=5;q=2},
    @{shape='highShelf';enabled=$true;frequencyHz=9000;gainDb=3;q=0.707}
)
$effects = @(
    @{kind='gain';enabled=$true;gainDb=-3},
    @{kind='equalizer';enabled=$true;bands=$bands},
    @{kind='compressor';enabled=$true;thresholdDb=-18}
)
$session = New-YapSession -AppPath $AppPath -Name redesign -Settings @{
    version=1;audio=@{enabled=$false;chain=@{bypassed=$false;effects=$effects}}
} -Ui @{SetupGuideSeen=$true;Width=$Width;Height=$Height;Theme=$Theme;Background='Mica'}
$board = New-Item -ItemType Directory -Force -Path (Join-Path $session.Profile 'MicChain/Soundboard')
$header = [Convert]::FromBase64String('UklGRmQGAABXQVZFZm10IBAAAAABAAEAQB8AAIA+AAACABAAZGF0YUAGAAA=')
$names = 'Welcome','Good morning','Applause','Goodbye','Intro','Intermission','New record','Victory','Laughter','Big surprise','Oops','Drum roll','Ping','Bell','Message','Chime'
$sounds = foreach ($i in 0..($names.Length-1)) {
    $file = "pad-$i.wav"
    [IO.File]::WriteAllBytes((Join-Path $board.FullName $file), [byte[]]($header + [byte[]]::new(1600)))
    @{id="pad-$i";name=$names[$i];file=$file;durationMs=100;color=@('Teal','Blue','Orange','Pink')[[int][math]::Floor($i/4)]}
}
@{sounds=$sounds;volume=1} | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $board.FullName 'soundboard.json')
function Save-ReviewPage([string]$Name) {
    $null = Save-YapCapture (Join-Path $folder.FullName "$Name.png")
    Write-Output "Captured $Name"
}
try {
    Start-YapApp
    Set-YapWindowSize $Width $Height
    Select-Element (Get-Name 'Edit Parametric EQ 2')
    Save-ReviewPage mic
    foreach ($page in 'Headphones','Mixer','Soundboard') {
        Select-Element (Get-Id "Section$page")
        Save-ReviewPage $page
    }
    Switch-YapSettings
    Select-Element (Get-Id 'AppearanceTab')
    Save-ReviewPage settings
    $toggle = Get-Id 'ConfirmRemovalToggle'
    Switch-Toggle $toggle
    $null = Wait-Until { (Get-YapPreferences).ConfirmEffectRemoval -eq $false } 'confirmation disabled' 5
    Switch-Toggle $toggle
    $null = Wait-Until { (Get-YapPreferences).ConfirmEffectRemoval -eq $true } 'confirmation enabled' 5
    Select-Element (Get-Id 'PluginsTab')
    Save-ReviewPage plugins
    Switch-YapSettings
    Select-Element (Get-Id 'SectionEffects')
    Invoke-Element (Get-Id 'SearchCommands')
    Save-ReviewPage search
} finally { Stop-YapApp }
