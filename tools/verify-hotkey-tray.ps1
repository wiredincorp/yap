# Check window lifetime with a shortcut configured. Never sends global keystrokes.
param([Parameter(Mandatory)][string]$AppPath)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
$session = New-YapSession -AppPath $AppPath -Name hotkey-tray -Settings @{
    version = 1; audio = @{ enabled = $false; chain = @{ bypassed = $false; effects = @() } }
} -Ui @{ SetupGuideSeen = $true; Hotkeys = @{ mute = 'Ctrl+Alt+Shift+F24' } }
try {
    Start-YapApp
    $null = [YapUiNative]::PostMessage($session.Handle, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
    $null = Wait-Until { -not [YapUiNative]::IsWindowVisible($session.Handle) } 'window to hide' 10
    if ($session.App.HasExited) { throw 'Closing the window dropped the hotkey process' }
    $start = [Diagnostics.ProcessStartInfo]::new($session.AppPath)
    $start.UseShellExecute = $false
    $start.Environment['APPDATA'] = $session.Profile
    $start.Environment['YAP_UI_TEST_SESSION'] = $session.Id
    $reopen = [Diagnostics.Process]::Start($start)
    $null = Wait-Until { [YapUiNative]::IsWindowVisible($session.Handle) -and $reopen.HasExited } 'original window to reopen' 15
    if ((Send-YapRequest 'engine.hello').result.pid -ne $session.EnginePid) { throw 'Reopening replaced the engine' }
    Write-Host 'PASS closing and reopening kept the same UI and engine'
    Invoke-YapRowAction 'yap menu' 'Quit yap'
    if (-not $session.App.WaitForExit(10000)) { throw 'Quit left the hotkey process running' }
    Write-Host 'PASS explicit Quit exited the UI'
}
finally {
    if (-not $session.App.HasExited) {
        try { $null = Send-YapRequest 'engine.shutdown' -TimeoutSeconds 3 } catch { }
        Invoke-Pump 500
    }
    Stop-YapApp
}
