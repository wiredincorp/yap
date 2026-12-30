<#
.SYNOPSIS
    Collects the evidence for a pull request: pictures of every page of the
    app, and what the app and the engine use while idle.

.DESCRIPTION
    Starts the built app on its own pipe with settings that are never saved, so
    a running yap is not touched. No keyboard or mouse input is sent, and only
    the test window is captured. Each window shows for a moment, then moves off
    the screen. Fails if a page does not open, comes out blank or does not close.

    Writes bench/tmp/proof/<commit>/report.md and the pictures beside it.

.EXAMPLE
    ./build.ps1 -Fast; ./tools/proof.ps1
    ./tools/proof.ps1 -Pages Soundboard -Sizes 420x720
#>
[CmdletBinding()]
param(
    [string]$App = 'target/release-test/yap.exe',
    [ValidateSet('Mic', 'Headphones', 'Mixer', 'Soundboard', 'Settings')]
    [string[]]$Pages = @('Mic', 'Headphones', 'Mixer', 'Soundboard', 'Settings'),
    [ValidatePattern('^\d+x\d+$')][string[]]$Sizes = @('1240x790')
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$exe = [IO.Path]::GetFullPath($App, $repo)
if (-not (Test-Path $exe)) { throw "$exe not found. Run ./build.ps1 -Fast first." }
$commit = git -C $repo rev-parse --short HEAD
$changed = if (git -C $repo status --porcelain) { ' with uncommitted changes' }
$out = Join-Path $repo "bench/tmp/proof/$commit"
New-Item -ItemType Directory -Force $out | Out-Null

Add-Type -AssemblyName System.Drawing, System.Windows.Forms
if (-not ('YapProof' -as [type])) {
    Add-Type @'
using System; using System.Runtime.InteropServices;
public static class YapProof {
    public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int w, int h, uint flags);
}
'@
}

# A page that failed to draw is one colour all over.
function Test-Blank([Drawing.Bitmap]$Picture) {
    $first = $Picture.GetPixel(0, 0).ToArgb()
    for ($x = 0; $x -lt $Picture.Width; $x += 7) {
        for ($y = 0; $y -lt $Picture.Height; $y += 7) {
            if ($Picture.GetPixel($x, $y).ToArgb() -ne $first) { return $false }
        }
    }
    return $true
}

function Save-Window([IntPtr]$Window, [string]$Path) {
    $rect = [YapProof+Rect]::new()
    $null = [YapProof]::GetClientRect($Window, [ref]$rect)
    $picture = [Drawing.Bitmap]::new([Math]::Max(1, $rect.Right), [Math]::Max(1, $rect.Bottom))
    $graphics = [Drawing.Graphics]::FromImage($picture)
    try {
        $dc = $graphics.GetHdc()
        # PW_CLIENTONLY | PW_RENDERFULLCONTENT
        try { $drawn = [YapProof]::PrintWindow($Window, $dc, 3) } finally { $graphics.ReleaseHdc($dc) }
        if (-not $drawn -or (Test-Blank $picture)) { throw "The page came out blank ($Path)." }
        $picture.Save($Path, [Drawing.Imaging.ImageFormat]::Png)
    }
    finally { $graphics.Dispose(); $picture.Dispose() }
}

# CPU as a share of one core over five seconds, and memory.
function Measure-Idle([Diagnostics.Process[]]$Processes) {
    $before = $Processes | ForEach-Object { $_.Refresh(); $_.TotalProcessorTime.TotalSeconds }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    Start-Sleep 5
    $seconds = $clock.Elapsed.TotalSeconds
    for ($i = 0; $i -lt $Processes.Count; $i++) {
        $process = $Processes[$i]; $process.Refresh()
        '| {0} | {1:n1}% of one core | {2:n0} MB |' -f $process.ProcessName,
            (100 * ($process.TotalProcessorTime.TotalSeconds - @($before)[$i]) / $seconds), ($process.WorkingSet64 / 1MB)
    }
}

$idle = @()
$pictures = foreach ($size in $Sizes) {
    foreach ($page in $Pages) {
        $pipe = "yap-proof-$([Guid]::NewGuid().ToString('N'))"
        $process = Start-Process $exe -PassThru -ArgumentList '--ephemeral', '--pipe', $pipe, '--tab', $page, '--size', $size
        $engine = $null
        try {
            $deadline = (Get-Date).AddSeconds(20)
            while ($process.MainWindowHandle -eq [IntPtr]::Zero) {
                if ($process.HasExited) { throw "yap closed while opening $page." }
                if ((Get-Date) -gt $deadline) { throw "$page did not open within 20 seconds." }
                Start-Sleep -Milliseconds 50; $process.Refresh()
            }
            $window = $process.MainWindowHandle
            $screen = [Windows.Forms.SystemInformation]::VirtualScreen
            # SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE
            $null = [YapProof]::SetWindowPos($window, [IntPtr]::Zero, $screen.Right + 64, $screen.Top, 0, 0, 0x15)
            Start-Sleep -Milliseconds 2500
            $child = Get-CimInstance Win32_Process -Filter "ParentProcessId=$($process.Id) AND Name='yap-engine.exe'"
            if (-not $child) { throw "$page opened without its engine." }
            $engine = Get-Process -Id $child.ProcessId
            $name = "$($page.ToLower())-$size.png"
            Save-Window $window (Join-Path $out $name)
            Write-Host "$page $size"
            if (-not $idle) { $idle = @(Measure-Idle @($process, $engine)) }
            $name
        }
        finally {
            if (-not $process.HasExited) {
                $null = $process.CloseMainWindow()
                if (-not $process.WaitForExit(15000)) { $process.Kill(); throw "yap did not close after showing $page." }
            }
            # It leaves by itself once its app is gone (--exit-when-idle).
            if ($engine -and -not $engine.WaitForExit(15000)) { throw "The engine stayed after showing $page." }
        }
    }
}

$report = @(
    "### Proof for $commit$changed", '',
    'Idle, with audio off:', '', '| | CPU | Memory |', '|---|---|---|'
    $idle
    ''
    $pictures | ForEach-Object { "![$_]($_)" }
)
Set-Content (Join-Path $out 'report.md') $report
Write-Host "Saved $(Join-Path $out 'report.md')"
