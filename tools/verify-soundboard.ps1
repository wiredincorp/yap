<#
.SYNOPSIS
Soundboard views, pictures and reordering in an isolated, muted session.
Seeds pads (silent WAVs) and generated pictures, then for each window size
captures every view (Small, Medium, Large, List), checks the toolbar stays in
the window, that the chosen view is kept in ui.json and that menu moves are
kept in soundboard.json. No sound plays; no keyboard or mouse input is sent.
#>
param(
    [Parameter(Mandatory)][string]$AppPath,
    [string]$OutDir = 'bench/tmp/soundboard',
    [ValidateSet('Dark', 'Light')][string]$Theme = 'Dark',
    [ValidateSet(100, 125, 150)][int]$Scale = 100,
    [string[]]$Sizes = @('420x720', '900x700', '1400x900', '2560x1400'),
    [switch]$Empty
)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
Add-Type -AssemblyName System.Drawing
$OutDir = [IO.Path]::GetFullPath($OutDir)
$null = New-Item -ItemType Directory -Force $OutDir
$settings = @{ version = 1; audio = @{ enabled = $false; chain = @{ bypassed = $false; effects = @() } } }
$session = New-YapSession -AppPath $AppPath -Name soundboard -Settings $settings -Ui @{ SetupGuideSeen = $true; Theme = $Theme; Scale = $Scale }
$folder = Join-Path $session.Profile 'MicChain/Soundboard'
$null = New-Item -ItemType Directory -Force $folder

function New-Picture([string]$Path, [int[]]$From, [int[]]$To, [string]$Mark) {
    $bitmap = [Drawing.Bitmap]::new(640, 480)
    $g = [Drawing.Graphics]::FromImage($bitmap)
    $g.SmoothingMode = 'AntiAlias'
    $brush = [Drawing.Drawing2D.LinearGradientBrush]::new([Drawing.Point]::new(0, 0), [Drawing.Point]::new(640, 480),
        [Drawing.Color]::FromArgb($From[0], $From[1], $From[2]), [Drawing.Color]::FromArgb($To[0], $To[1], $To[2]))
    $g.FillRectangle($brush, 0, 0, 640, 480)
    $font = [Drawing.Font]::new('Segoe UI', 150, [Drawing.FontStyle]::Bold)
    $g.DrawString($Mark, $font, [Drawing.Brushes]::White, 170, 70)
    $format = switch ([IO.Path]::GetExtension($Path)) { '.jpg' { 'Jpeg' } '.gif' { 'Gif' } '.bmp' { 'Bmp' } default { 'Png' } }
    $bitmap.Save($Path, [Drawing.Imaging.ImageFormat]::$format)
    $g.Dispose(); $bitmap.Dispose()
}

if (-not $Empty) {
    # A tenth of a second of silence per pad. No sound is triggered by this test.
    $header = [Convert]::FromBase64String('UklGRmQGAABXQVZFZm10IBAAAAABAAEAQB8AAIA+AAACABAAZGF0YUAGAAA=')
    $names = 'Airhorn', 'Drum roll please', 'Sad trombone', 'Applause', 'Bruh', 'Crickets', 'Record scratch',
        'Wow', 'A very long sound name that has to wrap onto more lines', 'Rimshot', 'Laugh track', 'Boing', 'Ding', 'Whoosh'
    $pictures = @{
        1 = @('horn.png', @(255, 94, 58), @(255, 196, 0), '!')
        3 = @('trombone.jpg', @(40, 60, 160), @(120, 40, 200), '?')
        4 = @('applause.png', @(250, 250, 250), @(220, 230, 240), '*')
        7 = @('scratch.gif', @(20, 20, 20), @(90, 90, 90), '@')
        9 = @('rimshot.bmp', @(0, 140, 120), @(166, 255, 0), '#')
        11 = @('boing.png', @(255, 0, 128), @(80, 0, 255), '~')
    }
    $sounds = for ($index = 0; $index -lt $names.Count; $index++) {
        $file = "pad-$index.wav"
        [IO.File]::WriteAllBytes((Join-Path $folder $file), [byte[]]($header + [byte[]]::new(1600)))
        $sound = [ordered]@{ id = "pad-$index"; name = $names[$index]; file = $file; durationMs = 100 + $index * 731 }
        if ($index -eq 2) { $sound.endMs = 90; $sound.volume = 0.5 }
        if ($pictures.ContainsKey($index)) {
            $p = $pictures[$index]
            New-Picture (Join-Path $folder $p[0]) $p[1] $p[2] $p[3]
            $sound.image = $p[0]
        }
        $sound
    }
    @{ sounds = @($sounds); volume = 1 } | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $folder 'soundboard.json')
}

$views = [ordered]@{ Small = 'Small pads'; Medium = 'Medium pads'; Large = 'Large pads'; List = 'List' }
$captures = @()
try {
    Start-YapApp
    Select-Element (Get-Id 'SectionSoundboard')
    foreach ($size in ($Sizes | ForEach-Object { $_ -split ',' })) {
        $w, $h = $size.Split('x') | ForEach-Object { [int]$_ }
        Set-YapWindowSize $w $h
        if ($Empty) {
            Assert-WithinWindow @('AddFirstSound') "empty soundboard at $size"
            $captures += Save-YapCapture (Join-Path $OutDir "$Theme-$Scale-$size-empty.png")
            continue
        }
        foreach ($view in $views.Keys) {
            $button = Get-Name $views[$view]
            if (-not $button.Current.BoundingRectangle.IsEmpty) {
                Select-Element $button
            } else {
                # Too narrow for the view switch: Ctrl+wheel and Ctrl+Plus/Minus remain; capture what shows.
                if ($view -ne 'Medium') { continue }
            }
            Invoke-Pump 500
            Assert-WithinWindow @('AddSounds') "soundboard $view at $size and $Scale%" -Names @('Stop all sounds')
            $captures += Save-YapCapture (Join-Path $OutDir "$Theme-$Scale-$size-$view.png")
        }
    }
    if (-not $Empty) {
        # The view is kept in ui.json.
        $null = Wait-Until { (Get-YapPreferences).SoundboardView -eq 'List' } 'ui.json to keep the List view' 5
        # Menu moves are kept in soundboard.json; the drag uses the same path.
        Select-Element (Get-Name 'Medium pads')
        Invoke-YapRowAction 'More for Airhorn' 'Move right'
        $order = Wait-Until {
            $saved = Get-Content (Join-Path $folder 'soundboard.json') -Raw | ConvertFrom-Json
            if ($saved.sounds[1].name -eq 'Airhorn') { $saved.sounds.name }
        } 'Airhorn to move right' 5
        Invoke-YapRowAction 'More for Airhorn' 'Move to end'
        $null = Wait-Until { ((Get-Content (Join-Path $folder 'soundboard.json') -Raw | ConvertFrom-Json).sounds | Select-Object -Last 1).name -eq 'Airhorn' } 'Airhorn to move to the end' 5
        $saved = Get-Content (Join-Path $folder 'soundboard.json') -Raw | ConvertFrom-Json
        if (@($saved.sounds | Where-Object image).Count -ne 6) { throw 'Pictures were lost from soundboard.json' }
        "order after moves: $($saved.sounds.name -join ', ')"
        $captures += Save-YapCapture (Join-Path $OutDir "$Theme-$Scale-after-moves.png")
    }
} finally {
    Stop-YapApp
}
$captures
