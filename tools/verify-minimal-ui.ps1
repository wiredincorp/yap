param(
    [Parameter(Mandatory)][string]$AppPath,
    [string]$OutDir = 'bench/tmp/minimal-ui'
)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
$effects = @(@{kind='gain';enabled=$true;gainDb=-3}, @{kind='compressor';enabled=$true;thresholdDb=-18})
$catalog = @(1..40 | ForEach-Object { @{path="C:/test/plugin$_.vst3";classId="test$_";name="A long plugin name $_";vendor='Example vendor';subCategories='Fx|Dynamics'} })
$null = New-YapSession -AppPath $AppPath -Name minimal -Settings @{version=1;audio=@{enabled=$false;chain=@{bypassed=$false;effects=$effects}}} -Ui @{Width=1000;Height=760;ChainWidth=300;Editor='Pop out'} -Catalog $catalog
$checks = [Collections.Generic.List[string]]::new()
function Search-Browser([string]$Query, [string]$Expected) {
    # Retry only opening/filtering, never a mutating Add action.
    for ($attempt=0; $attempt -lt 4; $attempt++) {
        $search = Find-Name 'Search effects'
        if (-not $search) { $search = Open-YapEffectBrowser }
        Set-Text $search $Query
        $deadline = [DateTime]::UtcNow.AddSeconds(3)
        while ([DateTime]::UtcNow -lt $deadline) {
            if ($item = Find-Name $Expected) { return $item }
            Invoke-Pump 150
        }
    }
    $null = Save-YapCapture (Join-Path $OutDir 'failed-search.png')
    throw "Search '$Query' did not find '$Expected'"
}
function Check-BrowserFrame([string]$Context) {
    for ($attempt=0; $attempt -lt 4; $attempt++) {
        $null = Open-YapEffectBrowser
        $list = Find-Id 'EffectBrowserList'
        $search = Find-Name 'Search effects'
        $footer = Find-Name 'Rescan plugins in Settings'
        if (-not $list -or -not $search -or -not $footer) { continue }
        try {
            $windowBounds = (Get-YapSession).Window.Current.BoundingRectangle
            foreach ($element in $list,$search,$footer) {
                $bounds = $element.Current.BoundingRectangle
                if ($bounds.IsEmpty -or $bounds.Width -le 0) { throw [System.Windows.Automation.ElementNotAvailableException]::new() }
                if ($bounds.Left -lt $windowBounds.Left -or $bounds.Right -gt $windowBounds.Right -or $bounds.Top -lt $windowBounds.Top -or $bounds.Bottom -gt $windowBounds.Bottom) {
                    throw "Browser control $($element.Current.Name) lies outside the window at $Context : $bounds vs $windowBounds"
                }
            }
            if ($list.GetCurrentPattern([System.Windows.Automation.ScrollPattern]::Pattern).Current.HorizontallyScrollable) { throw "Browser scrolls horizontally at $Context" }
            return
        } catch [System.Windows.Automation.ElementNotAvailableException] { }
    }
    throw "Browser did not stay open for layout checks at $Context"
}
try {
    Start-YapApp
    Set-YapWindowSize 1000 760
    Select-Element (Get-Name 'Edit Compressor 2')
    $windows = $Desktop.FindAll([System.Windows.Automation.TreeScope]::Children, (Get-YapSession).Filter)
    if ($windows.Count -ne 1) { throw "Selecting an effect opened another window ($($windows.Count) windows)" }
    $checks.Add('Selecting an effect in Pop out mode keeps it inline')
    foreach ($size in '1000x760','640x540','420x600') {
        $w,$h = $size.Split('x') | ForEach-Object { [int]$_ }
        Set-YapWindowSize $w $h
        Check-BrowserFrame $size
        $null = Save-YapCapture (Join-Path $OutDir "$size-browser.png")
        $null = Search-Browser 'high-pass' 'Add High-pass'
        # Filtering can rebuild the list once more; use the item that stays.
        Invoke-Pump 400
        if (Find-Name 'Add Gain') { throw 'Search did not filter Gain' }
        Invoke-Element (Search-Browser 'high-pass' 'Add High-pass')
        $null = Wait-Until { if (@((Send-YapRequest 'audio.getState').result.settings.chain.effects).Count -eq 3) { $true } } 'effect added'
        Invoke-YapRowAction 'Actions for High-pass 3' 'Remove'
        $checks.Add("$size browser fits, filters and adds effects")
        Write-Host "PASS $size browser fits, filters and adds effects"
        $null = Save-YapCapture (Join-Path $OutDir "$size-mixer.png")
        # Narrow windows move routing and presets to the Routing view.
        Show-YapView 'Routing'
        Assert-WithinWindow @('CaptureDevice','RenderDevice','PresetChoice','LogoMenuButton','StartButton','StopButton') $size
        if (Find-Id 'RoutingTab') { $null = Save-YapCapture (Join-Path $OutDir "$size-routing.png") }
        Show-YapView 'Editor'
        if (Find-Id 'EditorTab') {
            $null = Get-Id 'EffectResponsePlot'
            Assert-WithinWindow @('EffectResponsePlot') $size -HorizontalOnly
            $null = Save-YapCapture (Join-Path $OutDir "$size-editor.png")
            $checks.Add("$size shows Effects, Editor and Routing as tabs")
        }
        Show-YapView 'Effects'
    }
    Set-YapWindowSize 1000 760
    try { Select-Element (Get-Name 'Edit Compressor 2') }
    catch {
        $null = Save-YapCapture (Join-Path $OutDir 'failed-return-to-wide.png')
        $window = $Uia::FromHandle((Get-YapSession).Handle)
        $window.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition) |
            ForEach-Object { "$($_.Current.ClassName) $($_.Current.AutomationId) $($_.Current.Name)" } |
            Set-Content (Join-Path $OutDir 'failed-return-to-wide.txt')
        throw
    }
    Invoke-Element (Get-Name 'Pop out')
    $popup = Wait-Until {
        $all = $Desktop.FindAll([System.Windows.Automation.TreeScope]::Children, (Get-YapSession).Filter)
        $all | Where-Object { $_.Current.NativeWindowHandle -ne (Get-YapSession).Handle.ToInt32() }
    } 'explicit pop out'
    $null = Get-Id 'EffectTitleBar' $popup
    $null = Save-YapCapture (Join-Path $OutDir 'pop-out.png') -WindowHandle ([IntPtr]$popup.Current.NativeWindowHandle)
    Invoke-Element (Get-Name 'Dock' $popup)
    $checks.Add('Explicit pop out and dock work with a custom title bar')
    Switch-YapSettings
    Select-Element (Get-Id 'AboutButton')
    $null = Save-YapCapture (Join-Path $OutDir 'about.png')
    foreach ($scale in '125%','150%') {
        Select-Element (Get-Id 'AppearanceTab')
        Select-Choice 'ScaleChoice' $scale
        Switch-YapSettings
        Set-YapWindowSize 900 760
        Check-BrowserFrame $scale
        $null = Save-YapCapture (Join-Path $OutDir "$scale-browser.png")
        Invoke-Element (Search-Browser 'limiter' 'Add Limiter')
        $checks.Add("$scale menu remains usable")
        Switch-YapSettings
    }
    $status = Get-Id 'AudioStatus'
    if (Find-Id 'AudioStatusText') { throw 'Status label still occupies the header' }
    $checks.Add('Status is an accessible title bar indicator')
    @{checkedUtc=[DateTime]::UtcNow.ToString('o');appPath=[IO.Path]::GetFullPath($AppPath);checks=@($checks)} | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $OutDir 'results.json')
    $checks | ForEach-Object { "PASS $_" }
} finally { Stop-YapApp }
