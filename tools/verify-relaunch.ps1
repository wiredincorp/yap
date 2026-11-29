<#
.SYNOPSIS
Checks that yap opens again when it is started right after its window closes.
.DESCRIPTION
yap is single-instance: a second launch hands over to the first. The first
process can outlive its window, so a launch in that gap must open a new window
instead of handing over to a process that is going away.

Each round opens yap in an isolated, muted session (see YapUiTest.psm1), closes
it, starts it again after a delay measured from the window disappearing, and
expects a main window from the new process. Nothing uses UI Automation.
-Load adds busy processes, which makes the first process take longer to exit.
.EXAMPLE
./tools/verify-relaunch.ps1 -AppPath app/MicChain.App/bin/x64/Release/net10.0-windows10.0.26100.0/win-x64/yap.exe
#>
[CmdletBinding()]
param(
    [string]$AppPath = 'app/MicChain.App/bin/x64/Release/net10.0-windows10.0.26100.0/win-x64/yap.exe',
    [int[]]$DelaysMs = @(0, 20, 60, 150, 500),
    [ValidateRange(1, 50)][int]$Rounds = 4,
    [ValidateRange(0, 64)][int]$Load = 0
)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
$AppPath = (Resolve-Path $AppPath).Path
if (-not ('YapRelaunch' -as [type])) {
Add-Type @'
using System; using System.Diagnostics; using System.Runtime.InteropServices; using System.Text; using System.Threading;
public static class YapRelaunch {
 delegate bool Visit(IntPtr h, IntPtr l);
 [DllImport("user32.dll")] static extern bool EnumWindows(Visit v, IntPtr l);
 [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
 [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
 /// The process's visible main window, or zero once it exits or the time is up.
 public static IntPtr WaitWindow(Process process, int timeoutMs) {
  var watch = Stopwatch.StartNew(); uint wanted = (uint)process.Id;
  do {
   IntPtr found = IntPtr.Zero;
   EnumWindows((h, l) => {
    uint pid; GetWindowThreadProcessId(h, out pid);
    if (pid != wanted || !IsWindowVisible(h)) return true;
    var name = new StringBuilder(64); GetClassName(h, name, 64);
    if (name.ToString() != "WinUIDesktopWin32WindowClass") return true;
    found = h; return false;
   }, IntPtr.Zero);
   if (found != IntPtr.Zero) return found;
   Thread.Sleep(2);
  } while (watch.ElapsedMilliseconds < timeoutMs && !process.HasExited);
  return IntPtr.Zero;
 }
 public static void WaitHidden(IntPtr window, int timeoutMs) {
  var watch = Stopwatch.StartNew();
  while (IsWindowVisible(window) && watch.ElapsedMilliseconds < timeoutMs) Thread.Sleep(1);
 }
}
'@
}

function Start-Copy($Session) {
    $info = [Diagnostics.ProcessStartInfo]::new($AppPath)
    $info.UseShellExecute = $false
    $info.Environment['APPDATA'] = $Session.Profile
    $info.Environment['YAP_UI_TEST_SESSION'] = $Session.Id
    [Diagnostics.Process]::Start($info)
}
function Move-OffScreen([IntPtr]$Window) {
    $screen = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $null = [YapUiNative]::SetWindowPos($Window, [IntPtr]::Zero, $screen.Right + 64, $screen.Top, 0, 0, 0x15)
}

$busy = @(for ($n = 0; $n -lt $Load; $n++) { Start-Process pwsh -ArgumentList '-NoProfile', '-Command', 'while($true){}' -WindowStyle Hidden -PassThru })
$failures = 0
try {
    foreach ($delay in $DelaysMs) {
        $opened = 0; $overlapped = 0; $notes = @()
        for ($round = 1; $round -le $Rounds; $round++) {
            $session = New-YapSession -AppPath $AppPath -Name relaunch -Settings @{ version = 1; audio = @{ enabled = $false; chain = @{ bypassed = $false; effects = @() } } } -Ui @{ Width = 1000; Height = 760 }
            $first = $null; $second = $null
            try {
                $first = Start-Copy $session
                $window = [YapRelaunch]::WaitWindow($first, 30000)
                if ($window -eq [IntPtr]::Zero) { throw 'The first window did not open.' }
                Move-OffScreen $window
                Start-Sleep -Milliseconds 2000
                $null = [YapUiNative]::PostMessage($window, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
                [YapRelaunch]::WaitHidden($window, 15000)
                if ($delay) { Start-Sleep -Milliseconds $delay }
                if (-not $first.HasExited) { $overlapped++ }
                $second = Start-Copy $session
                $reopened = [YapRelaunch]::WaitWindow($second, 15000)
                if ($reopened -ne [IntPtr]::Zero) {
                    $opened++
                    Move-OffScreen $reopened
                    Start-Sleep -Milliseconds 1500
                    if ($second.HasExited) { $opened--; $notes += "round ${round}: opened, then exited with code $($second.ExitCode)" }
                    else { $null = [YapUiNative]::PostMessage($reopened, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) }
                }
                else { $notes += "round ${round}: no window ($(if ($second.HasExited) { "the second process exited with code $($second.ExitCode)" } else { 'the second process is still waiting' }))" }
                $null = $second.WaitForExit(10000)
            }
            finally {
                foreach ($process in $first, $second) { if ($process -and -not $process.HasExited) { $process.Kill(); $null = $process.WaitForExit(5000) } }
                $script:S = $null
                Remove-Item -LiteralPath $session.Profile -Recurse -Force -ErrorAction SilentlyContinue
            }
        }
        $result = if ($opened -eq $Rounds) { 'PASS' } else { $failures++; 'FAIL' }
        '{0}  {1,3} ms after the window closed: reopened {2}/{3} (first process still running in {4})' -f $result, $delay, $opened, $Rounds, $overlapped
        $notes | ForEach-Object { "      $_" }
    }
}
finally { $busy | Stop-Process -Force -ErrorAction SilentlyContinue }
if ($failures) { throw "yap did not always open again ($failures of $($DelaysMs.Count) delays failed)." }
