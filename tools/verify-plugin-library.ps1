param([Parameter(Mandatory)][string]$AppPath)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force

# A stand-in catalog: one plugin in two channel builds, a surround build, and two plain plugins.
$catalog = @(
    @{path='C:/test/shell.vst3';classId='A1';name='Alpha Mono';vendor='Example';subCategories='Fx|Dynamics'},
    @{path='C:/test/shell.vst3';classId='A2';name='Alpha Stereo';vendor='Example';subCategories='Fx|Dynamics'},
    @{path='C:/test/shell.vst3';classId='S';name='Space 5.1';vendor='Example';subCategories='Fx|Reverb|Surround'},
    @{path='C:/test/b.vst3';classId='B';name='Bravo';vendor='Example';subCategories='Fx|Reverb'},
    @{path='C:/test/c.vst3';classId='C';name='Charlie';vendor='Example';subCategories='Fx|EQ'})
$session = New-YapSession -AppPath $AppPath -Name plugin-library -Catalog $catalog -Settings @{
    version=1; audio=@{enabled=$false}
} -Ui @{Width=1180;Height=760}

try {
    Start-YapApp
    Switch-YapSettings
    Select-Element (Get-Id 'PluginsTab')
    $null = Wait-Until { Find-Name 'More for Bravo' } 'the plugin list' 10
    if (Find-Name 'More for Space 5.1') { throw 'A surround build is listed with the voice plugins' }
    if (-not (Find-Name 'Add Alpha to chain')) { throw 'Alpha Mono and Alpha Stereo are not one plugin' }
    Write-Host 'PASS Channel builds are one plugin and surround builds are filtered out'

    Invoke-Element (Get-Name 'Add Charlie to favorites')
    $null = Wait-Until { Find-Name 'Remove Charlie from favorites' } 'Charlie to become a favorite' 5
    Invoke-Element (Get-Name 'More for Bravo')
    Invoke-Pump 400
    Invoke-Element (Get-Name 'Hide from Add effect')
    $null = Wait-Until { -not (Find-Name 'More for Bravo') } 'Bravo to leave the list' 5
    Select-Choice 'PluginLibraryFilter' 'Hidden'
    $null = Wait-Until { Find-Name 'More for Bravo' } 'Bravo under Hidden' 5
    $shelf = Get-Content (Join-Path $session.Profile 'MicChain/plugin-library.json') -Raw | ConvertFrom-Json
    if (@($shelf.favorites).Count -ne 1 -or @($shelf.hidden).Count -ne 1) { throw "The library file has favorites=$($shelf.favorites) hidden=$($shelf.hidden)" }
    Write-Host 'PASS Favorites and hidden plugins are saved, and Hidden lists what was hidden'
    Select-Choice 'PluginLibraryFilter' 'All'

    Switch-YapSettings
    $null = Open-YapEffectBrowser
    $null = Wait-Until { Find-Name 'Favorites · 1' } 'the Favorites section' 5
    if (Find-Name 'Add plugin Bravo') { throw 'A hidden plugin is offered in Add effect' }
    if (Find-Name 'Add plugin Space 5.1') { throw 'A surround build is offered in Add effect' }
    Write-Host 'PASS Add effect starts with favorites and leaves out hidden and surround plugins'
} catch {
    $failure = $_
    try { $null = Save-YapCapture 'bench/tmp/plugin-library-failure.png' }
    catch { Write-Warning "No failure capture: $($_.Exception.Message)" }
    throw $failure
} finally {
    Stop-YapApp
}
