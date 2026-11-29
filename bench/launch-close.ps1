<#
.SYNOPSIS
Times how long yap takes to open and to close, in isolated, muted sessions.
.DESCRIPTION
Each run starts the app with its own profile, pipe and engine (see
tools/YapUiTest.psm1), so a running yap and its settings are never touched.
Every run starts a new engine: that is the slow case, when no engine is
running yet. With -EngineRunning an engine is started first, which is what
reopening the window from the notification area does.

Milestones, in milliseconds:
  visible      process start -> the main window is visible
  ready        process start -> connected, the transport buttons are enabled
  hidden       close request -> the window is gone
  appExit      close request -> the app process has exited
  engineExit   close request -> this session's engine has exited (it exits with
               the window because test engines run with --exit-when-idle)

These are warm starts: Windows already has the files cached, except perhaps on
the first run, which is reported separately. Polling 'ready' through UI
Automation adds a little time to it, the same for every build compared.
Other work on the PC, such as a build, slows every milestone and can add
multi-second outliers. The report records how busy the processors were before
and after the runs; compare builds only when both are low.
.EXAMPLE
./bench/launch-close.ps1 -AppPath app/MicChain.App/bin/x64/Release/net10.0-windows10.0.26100.0/win-x64/yap.exe -Runs 15
#>
[CmdletBinding()]
param(
    [string]$AppPath = 'app/MicChain.App/bin/x64/Release/net10.0-windows10.0.26100.0/win-x64/yap.exe',
    [ValidateRange(2, 100)][int]$Runs = 15,
    [switch]$EngineRunning,
    [string]$Label = 'current',
    [string]$OutputPath
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
Import-Module (Join-Path $repo 'tools/YapUiTest.psm1') -Force
$AppPath = (Resolve-Path $AppPath).Path
$enginePath = Join-Path (Split-Path $AppPath) 'yap-engine.exe'
if (-not $OutputPath) { $OutputPath = Join-Path $PSScriptRoot "tmp/launch-close-$Label-$(Get-Date -Format 'yyyyMMdd-HHmmss').json" }

if (-not ('YapTiming' -as [type])) {
Add-Type @'
using System; using System.Diagnostics; using System.Runtime.InteropServices; using System.Text; using System.Threading;
public static class YapTiming {
 delegate bool Visit(IntPtr h, IntPtr l);
 [DllImport("user32.dll")] static extern bool EnumWindows(Visit v, IntPtr l);
 [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
 [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] static extern bool IsWindow(IntPtr h);
 [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
 [DllImport("winmm.dll")] static extern uint timeBeginPeriod(uint ms);
 [DllImport("winmm.dll")] static extern uint timeEndPeriod(uint ms);
 public static void Precise(bool on) { if (on) timeBeginPeriod(1); else timeEndPeriod(1); }
 /// The process's visible WinUI window, or zero after the timeout.
 public static IntPtr WaitVisible(Process process, int timeoutMs) {
  var watch = Stopwatch.StartNew(); uint wanted = (uint)process.Id;
  while (watch.ElapsedMilliseconds < timeoutMs && !process.HasExited) {
   IntPtr found = IntPtr.Zero;
   EnumWindows((h, l) => {
    uint pid; GetWindowThreadProcessId(h, out pid);
    if (pid != wanted || !IsWindowVisible(h)) return true;
    var name = new StringBuilder(64); GetClassName(h, name, 64);
    if (name.ToString() != "WinUIDesktopWin32WindowClass") return true;
    found = h; return false;
   }, IntPtr.Zero);
   if (found != IntPtr.Zero) return found;
   Thread.Sleep(1);
  }
  return IntPtr.Zero;
 }
 public static bool WaitHidden(IntPtr window, int timeoutMs) {
  var watch = Stopwatch.StartNew();
  while (watch.ElapsedMilliseconds < timeoutMs) {
   if (!IsWindow(window) || !IsWindowVisible(window)) return true;
   Thread.Sleep(1);
  }
  return false;
 }
}
'@
}

function Measure-Run {
    $session = New-YapSession -AppPath $AppPath -Name launch -Settings @{ version = 1; audio = @{ enabled = $false; chain = @{ bypassed = $false; effects = @(@{ kind = 'gain'; enabled = $true; gainDb = 0 }, @{ kind = 'compressor'; enabled = $true; thresholdDb = -18 }) } } } -Ui @{ Width = 1180; Height = 760 }
    $app = $null; $engine = $null; $keepAlive = $null
    try {
        if ($EngineRunning) {
            $info = [Diagnostics.ProcessStartInfo]::new($enginePath)
            $info.UseShellExecute = $false; $info.CreateNoWindow = $true
            $info.Environment['APPDATA'] = $session.Profile
            foreach ($argument in '--pipe', "\\.\pipe\MicChain.UiTest.$($session.Id)", '--exit-when-idle', '--settings', (Join-Path $session.Profile 'MicChain/settings.json')) { $info.ArgumentList.Add($argument) }
            $engine = [Diagnostics.Process]::Start($info)
            # Hold a client open so the engine does not count as idle before the app connects.
            $keepAlive = [IO.Pipes.NamedPipeClientStream]::new('.', "MicChain.UiTest.$($session.Id)", [IO.Pipes.PipeDirection]::InOut, [IO.Pipes.PipeOptions]::Asynchronous)
            $keepAlive.Connect(10000)
            Start-Sleep -Milliseconds 500
        }
        $start = [Diagnostics.ProcessStartInfo]::new($AppPath)
        $start.UseShellExecute = $false
        $start.Environment['APPDATA'] = $session.Profile
        $start.Environment['YAP_UI_TEST_SESSION'] = $session.Id

        $watch = [Diagnostics.Stopwatch]::StartNew()
        $app = [Diagnostics.Process]::Start($start)
        $window = [YapTiming]::WaitVisible($app, 30000)
        if ($window -eq [IntPtr]::Zero) { throw 'The window did not appear within 30 seconds.' }
        $visible = $watch.Elapsed.TotalMilliseconds

        $root = $Uia::FromHandle($window)
        $byId = [System.Windows.Automation.PropertyCondition]::new($Uia::AutomationIdProperty, 'StartButton')
        $button = $null; $ready = $null
        while ($watch.Elapsed.TotalSeconds -lt 30) {
            try {
                if (-not $button) { $button = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $byId) }
                if ($button -and $button.Current.IsEnabled) { $ready = $watch.Elapsed.TotalMilliseconds; break }
            } catch [System.Windows.Automation.ElementNotAvailableException] { $button = $null }
            [Threading.Thread]::Sleep(5)
        }
        if ($null -eq $ready) { throw 'The app did not connect within 30 seconds.' }
        $session.App = $app; $session.Handle = $window
        if (-not $engine) { $engine = [Diagnostics.Process]::GetProcessById([int](Send-YapRequest 'engine.hello').result.pid) }
        $null = $engine.Handle # Keeps the exit observable after the process ends.
        # Off the user's screens, like every other check; then let startup work settle.
        $screen = [System.Windows.Forms.SystemInformation]::VirtualScreen
        $null = [YapUiNative]::SetWindowPos($window, [IntPtr]::Zero, $screen.Right + 64, $screen.Top, 0, 0, 0x15)
        Start-Sleep -Milliseconds 1500
        if ($keepAlive) { $keepAlive.Dispose(); $keepAlive = $null }

        $closeRequested = [DateTime]::Now
        $watch.Restart()
        $null = [YapUiNative]::PostMessage($window, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
        if (-not [YapTiming]::WaitHidden($window, 15000)) { throw 'The window did not close within 15 seconds.' }
        $hidden = $watch.Elapsed.TotalMilliseconds
        if (-not $app.WaitForExit(15000)) { throw 'The app did not exit within 15 seconds.' }
        if (-not $engine.WaitForExit(15000)) { throw 'The engine did not exit within 15 seconds.' }
        # Windows records each exit time, so waiting for one does not delay the other.
        $appExit = ($app.ExitTime - $closeRequested).TotalMilliseconds
        $engineExit = ($engine.ExitTime - $closeRequested).TotalMilliseconds
        [pscustomobject]@{
            visible = [Math]::Round($visible, 1); ready = [Math]::Round($ready, 1); hidden = [Math]::Round($hidden, 1)
            appExit = [Math]::Round($appExit, 1); engineExit = [Math]::Round($engineExit, 1); exitCode = $app.ExitCode
        }
    }
    finally {
        if ($keepAlive) { $keepAlive.Dispose() }
        foreach ($process in $app, $engine) { if ($process -and -not $process.HasExited) { $process.Kill() } }
        Remove-Item -LiteralPath $session.Profile -Recurse -Force -ErrorAction SilentlyContinue
    }
}

function Get-Summary([double[]]$Values) {
    $sorted = @($Values | Sort-Object)
    [ordered]@{
        median = $sorted[[int][Math]::Floor(($sorted.Count - 1) / 2)]
        p90 = $sorted[[int][Math]::Ceiling(0.9 * $sorted.Count) - 1]
        min = $sorted[0]; max = $sorted[-1]
    }
}

function Get-CpuBusy { [Math]::Round((Get-CimInstance Win32_PerfFormattedData_PerfOS_Processor -Filter "Name='_Total'").PercentProcessorTime) }

$busyBefore = Get-CpuBusy
[YapTiming]::Precise($true)
try {
    $samples = @(for ($i = 1; $i -le $Runs; $i++) {
        $sample = Measure-Run
        Write-Host ('{0,2}: visible {1,7} | ready {2,7} | hidden {3,6} | app exit {4,6} | engine exit {5,6}' -f $i, $sample.visible, $sample.ready, $sample.hidden, $sample.appExit, $sample.engineExit)
        $sample
    })
}
finally { [YapTiming]::Precise($false) }
$busyAfter = Get-CpuBusy

$warm = @($samples | Select-Object -Skip 1)
$summary = [ordered]@{}
foreach ($name in 'visible', 'ready', 'hidden', 'appExit', 'engineExit') { $summary[$name] = Get-Summary @($warm.$name) }
$report = [ordered]@{
    capturedUtc = [DateTime]::UtcNow.ToString('o'); label = $Label; engineAlreadyRunning = [bool]$EngineRunning
    appSha256 = (Get-FileHash $AppPath).Hash; assemblySha256 = (Get-FileHash ([IO.Path]::ChangeExtension($AppPath, '.dll'))).Hash
    engineSha256 = (Get-FileHash $enginePath).Hash
    cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1 -ExpandProperty Name)
    cpuBusyPercentBefore = $busyBefore; cpuBusyPercentAfter = $busyAfter
    firstRun = $samples[0]; warmRuns = $warm.Count; warm = $summary; samples = $samples
}
New-Item -ItemType Directory -Force (Split-Path ([IO.Path]::GetFullPath($OutputPath)) -Parent) | Out-Null
$report | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $OutputPath
Write-Host "`n$Label, median of $($warm.Count) warm runs (p90):"
foreach ($name in $summary.Keys) { Write-Host ('  {0,-11}{1,8:N0} ms  ({2:N0})' -f $name, $summary[$name].median, $summary[$name].p90) }
Write-Host "Processors busy before/after: $busyBefore% / $busyAfter%"
Write-Host "Report: $OutputPath"
