<#
.SYNOPSIS
    Installs a published yap, then a new installer over it the way yap's own
    updater does, and checks what is left. For CI: it installs yap for the
    current user, so it refuses to run on a PC that already has it.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Installer,
    # The last release with the WinUI app.
    [string]$From = '1.5.0-a'
)
$ErrorActionPreference = 'Stop'
$folder = Join-Path $env:LOCALAPPDATA 'Programs\yap'
if (Test-Path $folder) { throw "$folder exists. This test only runs where yap is not installed." }

function Install([string]$Path, [string[]]$More) {
    $log = Join-Path $env:TEMP "yap-setup-$(Get-Random).log"
    # What both updaters pass (AppUpdate.cs, update.rs).
    $arguments = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/NOCANCEL', '/CLOSEAPPLICATIONS', '/FORCECLOSEAPPLICATIONS', "/LOG=$log") + $More
    $setup = Start-Process $Path -ArgumentList $arguments -PassThru
    if (-not $setup.WaitForExit(180000)) { throw "$Path did not finish." }
    if ($setup.ExitCode -ne 0) { Get-Content $log -Tail 40; throw "$Path failed with exit code $($setup.ExitCode)." }
}
function Assert([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw "FAILED: $Message" }
    Write-Host "ok: $Message"
}

$download = Join-Path $env:TEMP "yap-old-$(Get-Random)"
gh release download "v$From" --repo wiredincorp/yap --pattern '*.exe' --dir $download
if ($LASTEXITCODE -ne 0) { throw 'The old installer could not be downloaded.' }
Install (Get-Item "$download\*.exe").FullName
Assert (Test-Path "$folder\Microsoft.UI.Xaml.Controls.dll") "yap $From is installed"
$before = (Get-ChildItem $folder -Recurse -File | Measure-Object Length -Sum).Sum
# Someone else's file in the folder stays.
Set-Content "$folder\mine.dll" 'keep me'
$settings = Join-Path $env:APPDATA 'MicChain\ui.json'
New-Item -ItemType Directory -Force (Split-Path $settings) | Out-Null
Set-Content $settings '{"Theme":"Light","AutoUpdate":false}'

Install $Installer '/RELAUNCH=1'
$version = (Select-String -Path (Join-Path $PSScriptRoot '..\Cargo.toml') -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches.Groups[1].Value
Assert ((Get-Item "$folder\yap.exe").VersionInfo.ProductVersion -eq $version) "yap.exe is $version"
Assert (Test-Path "$folder\mine.dll") 'an unrelated file is still there'
Remove-Item "$folder\mine.dll"
$left = Get-ChildItem $folder -Recurse -File | Where-Object { $_.FullName -notlike "$folder\licenses\*" } | ForEach-Object Name | Sort-Object
Assert (($left -join ' ') -eq 'unins000.dat unins000.exe yap-engine.exe yap.exe') "only yap is left ($($left -join ' '))"
Assert (-not (Get-ChildItem $folder -Directory | Where-Object Name -ne 'licenses')) 'no empty folders are left'
Assert ((Get-Content $settings -Raw) -like '*"Theme":"Light"*') 'the settings are untouched'
$after = (Get-ChildItem $folder -Recurse -File | Measure-Object Length -Sum).Sum
Write-Host ('Installed size: {0:N0} MB before, {1:N0} MB after' -f ($before / 1MB), ($after / 1MB))

# "Restart to update" opens the new yap, which starts its engine.
$deadline = (Get-Date).AddSeconds(30)
do {
    Start-Sleep -Milliseconds 500
    $app = Get-Process yap -ErrorAction SilentlyContinue | Where-Object Path -eq "$folder\yap.exe"
    $engine = Get-Process yap-engine -ErrorAction SilentlyContinue
} until (($app -and $app.MainWindowHandle -ne 0 -and $engine) -or (Get-Date) -gt $deadline)
Assert ([bool]$app) 'the new yap was started again'
Assert ($app.MainWindowHandle -ne 0) 'its window is open'
Assert ([bool]$engine) 'its audio engine runs'

# A second start, such as from the tray icon, uses the open window.
$second = Start-Process "$folder\yap.exe" -PassThru
Assert ($second.WaitForExit(10000)) 'a second start closes itself'
Assert (-not $app.HasExited) 'the first yap stays open'

# The part for AI apps is only there when chosen, and an update keeps the choice.
$mcp = "$folder\yap-mcp.exe"
# This is how yap adds it later, from its own dialog (run_installer, update.rs).
Install $Installer '/RELAUNCH=1', '/MERGETASKS=mcp'
Assert (Test-Path $mcp) 'yap-mcp is installed when chosen'
$help = & $mcp help
Assert ($LASTEXITCODE -eq 0 -and "$help" -like '*yap-mcp setup*') 'yap-mcp starts'
Install $Installer
Assert (Test-Path $mcp) 'an update keeps yap-mcp'
Install $Installer '/MERGETASKS=!mcp'
Assert (-not (Test-Path $mcp)) 'yap-mcp goes when it is unticked'
Assert (Test-Path "$folder\yap.exe") 'yap stays'
