<#
Shared helpers for verify-native-plugins.ps1 and capture-native-pages.ps1.

Every session is isolated: its own APPDATA profile under bench/tmp, its own
YAP_UI_TEST_SESSION (so its own engine pipe and instance key), and an engine
that exits when the test app closes. The user's running app, engine and data
are never addressed. Audio is seeded muted with monitoring off, and nothing
here sends keyboard or mouse input: controls are driven through UI Automation
patterns, and captures render the test window itself (PrintWindow), so other
windows on the desktop are neither read nor brought to the front.
#>
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
if (-not ('YapUiNative' -as [type])) {
Add-Type @'
using System;using System.Runtime.InteropServices;using System.Text;using System.Collections.Generic;
public static class YapUiNative {
 public delegate bool Visit(IntPtr h,IntPtr l);
 [DllImport("user32.dll")]public static extern bool EnumWindows(Visit v,IntPtr l);
 [DllImport("user32.dll")]public static extern bool EnumChildWindows(IntPtr p,Visit v,IntPtr l);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)]public static extern int GetClassName(IntPtr h,StringBuilder s,int n);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)]public static extern int GetWindowText(IntPtr h,StringBuilder s,int n);
 [DllImport("user32.dll")]public static extern uint GetWindowThreadProcessId(IntPtr h,out uint pid);
 [DllImport("user32.dll")]public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")]public static extern bool IsIconic(IntPtr h);
 [DllImport("user32.dll")]public static extern bool ShowWindow(IntPtr h,int command);
 [DllImport("user32.dll")]public static extern IntPtr GetParent(IntPtr h);
 [DllImport("user32.dll")]public static extern bool GetWindowRect(IntPtr h,out Rect r);
 [DllImport("user32.dll")]public static extern bool GetClientRect(IntPtr h,out Rect r);
 [DllImport("user32.dll")]public static extern bool ClientToScreen(IntPtr h,ref Point p);
 [DllImport("user32.dll")]public static extern int GetWindowRgnBox(IntPtr h,out Rect r);
 [DllImport("user32.dll")]public static extern bool PostMessage(IntPtr h,uint m,IntPtr w,IntPtr l);
 [DllImport("user32.dll")]public static extern bool SetWindowPos(IntPtr h,IntPtr a,int x,int y,int w,int ht,uint f);
 [DllImport("user32.dll",SetLastError=true)]public static extern bool PrintWindow(IntPtr h,IntPtr dc,uint flags);
 [DllImport("user32.dll")]public static extern uint GetDpiForWindow(IntPtr h);
 /// Visible plugin editor windows of a process: children of parent, or top-level when parent is zero.
 public static List<IntPtr> Editors(IntPtr parent,uint pid){
  var found=new List<IntPtr>();
  Visit visit=(h,l)=>{ uint owner; GetWindowThreadProcessId(h,out owner); var c=new StringBuilder(64); GetClassName(h,c,64);
   if(owner==pid && c.ToString()=="YapPluginEditor" && IsWindowVisible(h) && (parent==IntPtr.Zero || GetParent(h)==parent)){found.Add(h);} return true; };
  if(parent==IntPtr.Zero){EnumWindows(visit,IntPtr.Zero);}else{EnumChildWindows(parent,visit,IntPtr.Zero);}
  return found;
 }
 public struct Rect {public int Left,Top,Right,Bottom;}
 public struct Point {public int X,Y;}
}
'@
}

$script:Uia = [System.Windows.Automation.AutomationElement]
$script:Desktop = [System.Windows.Automation.AutomationElement]::RootElement
$script:S = $null

function New-YapSession {
    <# Creates an isolated profile. $Settings and $Ui are hashtables written as settings.json and ui.json. #>
    param([Parameter(Mandatory)][string]$AppPath, [Parameter(Mandatory)][hashtable]$Settings, [hashtable]$Ui = @{}, [object[]]$Catalog, [string]$Name = 'ui')
    $repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
    $id = [Guid]::NewGuid().ToString('N')
    $profilePath = Join-Path $repo "bench/tmp/yap-$Name-$id"
    New-Item -ItemType Directory -Force (Join-Path $profilePath 'MicChain') | Out-Null
    # Never audible: the seeded route is muted with monitoring off.
    $Settings.audio.muted = $true; $Settings.audio.monitorEnabled = $false
    $Settings | ConvertTo-Json -Depth 12 | Set-Content (Join-Path $profilePath 'MicChain/settings.json')
    $Ui | ConvertTo-Json | Set-Content (Join-Path $profilePath 'MicChain/ui.json')
    if ($Catalog) { ConvertTo-Json -Depth 5 @($Catalog) | Set-Content (Join-Path $profilePath 'MicChain/plugin-scan.json') }
    $script:S = [pscustomobject]@{
        Id = $id; Profile = $profilePath; AppPath = [IO.Path]::GetFullPath($AppPath)
        App = $null; Filter = $null; Window = $null; Handle = [IntPtr]::Zero; EnginePid = [uint32]0
        Width = 0; Height = 0
    }
    return $script:S
}

function Get-YapSession { $script:S }

function Invoke-Pump([int]$Milliseconds) {
    $end = [DateTime]::UtcNow.AddMilliseconds($Milliseconds)
    # Keeps the automation client's thread responsive to native notifications.
    while ([DateTime]::UtcNow -lt $end) { [Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 25 }
}

function Wait-Until([scriptblock]$__probe, [string]$__what, [int]$__seconds = 30) {
    # Odd parameter names: the probe runs with dynamic scope and must not see them.
    $__deadline = [DateTime]::UtcNow.AddSeconds($__seconds)
    while ([DateTime]::UtcNow -lt $__deadline) {
        if ($script:S.App -and $script:S.App.HasExited) { throw "The test app exited while waiting for $__what" }
        $__value = & $__probe
        if ($__value) { return $__value }
        Invoke-Pump 150
    }
    throw "Timed out waiting for $__what"
}

function Start-YapApp {
    <# $Environment adds variables for the test app only, such as YAP_UI_TEST_CABLE_ENDPOINTS. #>
    param([hashtable]$Environment = @{})
    $start = [Diagnostics.ProcessStartInfo]::new($script:S.AppPath)
    $start.UseShellExecute = $false
    $start.Environment['APPDATA'] = $script:S.Profile
    $start.Environment['YAP_UI_TEST_SESSION'] = $script:S.Id
    foreach ($name in $Environment.Keys) { $start.Environment[$name] = [string]$Environment[$name] }
    $script:S.App = [Diagnostics.Process]::Start($start)
    $script:S.Filter = [System.Windows.Automation.PropertyCondition]::new($Uia::ProcessIdProperty, $script:S.App.Id)
    # While it starts, the app briefly owns other top-level windows (such as
    # InputSiteWindowClass). Taking one of those sends Stop-YapApp's close
    # request to the wrong window, and the app looks as if it will not close.
    $mainWindow = [System.Windows.Automation.AndCondition]::new($script:S.Filter,
        [System.Windows.Automation.PropertyCondition]::new($Uia::ClassNameProperty, 'WinUIDesktopWin32WindowClass'))
    $script:S.Window = Wait-Until { $Desktop.FindFirst([System.Windows.Automation.TreeScope]::Children, $mainWindow) } 'the app window' 20
    $script:S.Handle = [IntPtr]$script:S.Window.Current.NativeWindowHandle
    # Move off the user's screens straight away; see Set-YapWindowSize.
    [YapUiNative+Rect]$r = New-Object YapUiNative+Rect; $null = [YapUiNative]::GetWindowRect($script:S.Handle, [ref]$r)
    $virtualScreen = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $null = [YapUiNative]::SetWindowPos($script:S.Handle, [IntPtr]::Zero, $virtualScreen.Right + 64, $virtualScreen.Top, 0, 0, 0x15)
    # The native window exists before Root.Loaded restores its saved dimensions.
    # Wait for the connected transport before sampling its final startup size.
    $null = Wait-Until {
        $playButton = Find-Id 'PlayButton'
        $playButton -and $playButton.Current.IsEnabled
    } 'the app to connect and finish loading' 30
    $script:S.EnginePid = [uint32](Send-YapRequest 'engine.hello').result.pid
    Invoke-Pump 600
}

function Stop-YapApp {
    <# Stops this session's audio, closes its window and waits for its engine to leave. #>
    try { $null = Send-YapRequest 'audio.stop' } catch { }
    $app = $script:S.App
    if ($app -and -not $app.HasExited) {
        $null = [YapUiNative]::PostMessage($script:S.Handle, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
        $deadline = [DateTime]::UtcNow.AddSeconds(15)
        while (-not $app.HasExited -and [DateTime]::UtcNow -lt $deadline) { Invoke-Pump 50 }
        if (-not $app.HasExited) { $app.Kill(); throw 'The test app did not close within 15 seconds' }
    }
    try { $null = Send-YapRequest 'engine.shutdown' -TimeoutSeconds 3 } catch { }
}

function Send-YapRequest([string]$Method, $Params = $null, [int]$TimeoutSeconds = 30) {
    # This session's pipe name addresses only the engine started for this test.
    $pipe = [IO.Pipes.NamedPipeClientStream]::new('.', "MicChain.UiTest.$($script:S.Id)", [IO.Pipes.PipeDirection]::InOut, [IO.Pipes.PipeOptions]::Asynchronous)
    $pipe.Connect(3000)
    $writer = [IO.StreamWriter]::new($pipe, [Text.UTF8Encoding]::new($false), 4096, $true)
    $reader = [IO.StreamReader]::new($pipe, [Text.UTF8Encoding]::new($false), $false, 4096, $true)
    try {
        $body = @{ id = 7; method = $Method }; if ($Params) { $body.params = $Params }
        $writer.WriteLine(($body | ConvertTo-Json -Compress -Depth 10)); $writer.Flush()
        do {
            $line = $reader.ReadLineAsync().WaitAsync([TimeSpan]::FromSeconds($TimeoutSeconds)).GetAwaiter().GetResult()
            if ($null -eq $line) { throw "The engine closed the pipe during $Method" }
            $reply = $line | ConvertFrom-Json
        } while ($reply.id -ne 7)
        return $reply
    } finally { $writer.Dispose(); $reader.Dispose(); $pipe.Dispose() }
}

function Get-YapSavedSettings { Get-Content (Join-Path $script:S.Profile 'MicChain/settings.json') -Raw | ConvertFrom-Json }
function Get-YapPreferences { Get-Content (Join-Path $script:S.Profile 'MicChain/ui.json') -Raw | ConvertFrom-Json }

function Restore-YapTestWindow {
    if ($script:S -and $script:S.Handle -ne [IntPtr]::Zero -and [YapUiNative]::IsIconic($script:S.Handle)) {
        $null = [YapUiNative]::ShowWindow($script:S.Handle, 4)
        if ($script:S.Width -gt 0) {
            $screen = [System.Windows.Forms.SystemInformation]::VirtualScreen
            $null = [YapUiNative]::SetWindowPos($script:S.Handle, [IntPtr]::Zero, $screen.Right + 64, $screen.Top, $script:S.Width, $script:S.Height, 0x14)
        }
        Invoke-Pump 400
    }
}

function Find-YapControl($Property, [string]$Value, $Scope) {
    Restore-YapTestWindow
    $subtree = [System.Windows.Automation.TreeScope]::Descendants
    $condition = [System.Windows.Automation.AndCondition]::new($script:S.Filter,
        [System.Windows.Automation.PropertyCondition]::new($Property, $Value))
    if ($Scope) { return $Scope.FindFirst($subtree, $condition) }
    # The desktop can omit the contents of a recently resized off-screen window.
    # Query its provider directly first, then look for popups and other windows.
    if ($script:S.Handle -ne [IntPtr]::Zero) {
        try {
            $window = $Uia::FromHandle($script:S.Handle)
            if ($element = $window.FindFirst($subtree, $condition)) { return $element }
        } catch [System.Windows.Automation.ElementNotAvailableException] { }
    }
    $Desktop.FindFirst($subtree, $condition)
}
function Find-Name([string]$Name, $Scope) { Find-YapControl $Uia::NameProperty $Name $Scope }
function Find-Id([string]$Id, $Scope) { Find-YapControl $Uia::AutomationIdProperty $Id $Scope }
function Get-Name([string]$Name, $Scope) { Wait-Until { Find-Name $Name $Scope } "'$Name'" 10 }
function Get-Id([string]$Id, $Scope) { Wait-Until { Find-Id $Id $Scope } "#$Id" 10 }

function Invoke-Element($Element) {
    [object]$scroll = $null
    if ($Element.TryGetCurrentPattern([System.Windows.Automation.ScrollItemPattern]::Pattern, [ref]$scroll)) { $scroll.ScrollIntoView() }
    $Element.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke(); Invoke-Pump 400
}
function Select-Element($Element) {
    $Element.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select(); Invoke-Pump 500
}
function Set-Range($Element, [double]$Value) {
    $Element.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).SetValue($Value); Invoke-Pump 350
}
function Get-Range($Element) { $Element.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).Current.Value }
function Set-Text($Element, [string]$Value) {
    $Element.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($Value); Invoke-Pump 350
}
function Switch-Toggle($Element) { $Element.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle(); Invoke-Pump 450 }

function Select-Choice([string]$ComboId, [string]$Value) {
    <#
    Selects the choice named $Value in a ComboBox (opening it) or a segmented
    control (a group of radio buttons), found by automation ID.
    #>
    $combo = Get-Id $ComboId
    [object]$scroll = $null
    if ($combo.TryGetCurrentPattern([System.Windows.Automation.ScrollItemPattern]::Pattern, [ref]$scroll)) { $scroll.ScrollIntoView() }
    [object]$expand = $null
    if (-not $combo.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$expand)) {
        $segment = Wait-Until {
            $combo.FindFirst([System.Windows.Automation.TreeScope]::Descendants,
                [System.Windows.Automation.PropertyCondition]::new($Uia::NameProperty, $Value))
        } "the '$Value' segment in $ComboId" 10
        $segment.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select(); Invoke-Pump 350
        return
    }
    $pattern = $combo.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern); $pattern.Expand(); Invoke-Pump 200
    $condition = [System.Windows.Automation.AndCondition]::new($script:S.Filter,
        [System.Windows.Automation.PropertyCondition]::new($Uia::NameProperty, $Value),
        [System.Windows.Automation.PropertyCondition]::new($Uia::ControlTypeProperty, [System.Windows.Automation.ControlType]::ListItem))
    $item = Wait-Until {
        if ($pattern.Current.ExpandCollapseState -eq [System.Windows.Automation.ExpandCollapseState]::Collapsed) { $pattern.Expand() }
        $Desktop.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
    } "the '$Value' choice in $ComboId" 10
    $item.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
    $pattern.Collapse(); Invoke-Pump 350
}

function Switch-YapSettings {
    <#
    Opens Settings from the yap menu (the logo), or returns to the mixer with
    Settings' back arrow (SettingsButton, named "Return to mixer"). Settings
    reopens at the section it last showed.
    #>
    $back = Find-Id 'SettingsButton'
    if ($back -and -not $back.Current.BoundingRectangle.IsEmpty) { Invoke-Element $back; return }
    # The yap menu is light-dismiss and can close as it opens; reopen it until Settings shows.
    Invoke-YapRowAction 'yap menu' 'Settings'
    $null = Wait-Until { $b = Find-Id 'SettingsButton'; $b -and -not $b.Current.BoundingRectangle.IsEmpty } 'Settings to open' 10
}

function Show-YapView([ValidateSet('Effects', 'Editor', 'Routing')][string]$Name) {
    <#
    Narrow windows show one mixer view at a time, chosen with a segmented
    control (EffectsTab, EditorTab, RoutingTab); this selects one. Wider
    windows show everything at once and have no such control, so it does nothing.
    #>
    $tab = Find-Id "${Name}Tab"
    if (-not $tab -or $tab.Current.BoundingRectangle.IsEmpty) { return }
    $item = $tab.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
    if (-not $item.Current.IsSelected) { $item.Select(); Invoke-Pump 500 }
}

function Get-YapOutputId {
    <#
    The control that chooses yap's output: the Output list in the Routing view
    of narrow windows, the footer's output button (with the virtual mic) in
    wider ones.
    #>
    $tab = Find-Id 'RoutingTab'
    if ($tab -and -not $tab.Current.BoundingRectangle.IsEmpty) { 'RenderDevice' } else { 'StreamStatus' }
}

function Get-YapInputId {
    <#
    The control that chooses yap's input: the Input list in the Routing view
    of narrow windows, the footer's microphone pill in wider ones.
    #>
    $tab = Find-Id 'RoutingTab'
    if ($tab -and -not $tab.Current.BoundingRectangle.IsEmpty) { 'CaptureDevice' } else { 'MicStatus' }
}

function Invoke-MenuItem([string]$Name) {
    $condition = [System.Windows.Automation.AndCondition]::new($script:S.Filter,
        [System.Windows.Automation.PropertyCondition]::new($Uia::NameProperty, $Name),
        [System.Windows.Automation.PropertyCondition]::new($Uia::ControlTypeProperty, [System.Windows.Automation.ControlType]::MenuItem))
    Invoke-Element (Wait-Until { $Desktop.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition) } "menu item '$Name'" 10)
}

function Invoke-YapRowAction([string]$ButtonName, [string]$ItemName) {
    # Off-screen light-dismiss menus can close as they open. Reopen until the
    # item is present, then invoke it once; never replay an already invoked action.
    $condition = [System.Windows.Automation.AndCondition]::new($script:S.Filter,
        [System.Windows.Automation.PropertyCondition]::new($Uia::NameProperty, $ItemName),
        [System.Windows.Automation.PropertyCondition]::new($Uia::ControlTypeProperty, [System.Windows.Automation.ControlType]::MenuItem))
    for ($attempt = 0; $attempt -lt 4; $attempt++) {
        if ($item = $Desktop.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)) { Invoke-Element $item; return }
        # Opening a flyout fails while another one (the effect browser, or this
        # menu from the previous attempt) is still closing; opening is harmless to retry.
        try { Invoke-Element (Get-Name $ButtonName) }
        catch [System.Management.Automation.MethodInvocationException] { Invoke-Pump 600; continue }
        $deadline = [DateTime]::UtcNow.AddSeconds(3)
        while ([DateTime]::UtcNow -lt $deadline) {
            $item = $Desktop.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
            if ($item) { Invoke-Element $item; return }
            Invoke-Pump 150
        }
    }
    throw "The '$ItemName' menu did not stay open for $ButtonName"
}

function Open-YapEffectBrowser {
    # A result may be filtered out or below the fold. Find the browser by
    # its search box, which stays visible while the in-window pane is open.
    return Wait-Until {
        $search = Find-Name 'Search effects'
        if ($search -and -not $search.Current.BoundingRectangle.IsEmpty) { return $search }
        $button = Find-Id 'AddEffect'
        if ($button -and $button.Current.IsEnabled) {
            try { Invoke-Element $button }
            catch [System.Management.Automation.MethodInvocationException] { }
        }
    } 'the effect browser search box' 15
}

function Get-PluginEditors([IntPtr]$Parent) {
    <# Visible plugin editor windows of this session's engine; $Parent zero lists top-level ones. #>
    $found = @()
    foreach ($h in [YapUiNative]::Editors($Parent, $script:S.EnginePid)) {
        $sb = [Text.StringBuilder]::new(256); $null = [YapUiNative]::GetWindowText($h, $sb, 256)
        $found += [pscustomobject]@{ handle = $h; title = $sb.ToString() }
    }
    return , $found
}

function Set-YapWindowSize([int]$Width, [int]$Height) {
    <#
    Places the test window just past the right edge of the virtual desktop, so
    it neither covers the user's work nor gets moved by it, and sizes it.
    Captures use PrintWindow, which renders off-screen windows too.
    SWP_NOZORDER | SWP_NOACTIVATE: the window is never brought forward.
    #>
    $script:S.Width = $Width; $script:S.Height = $Height
    $virtualScreen = [System.Windows.Forms.SystemInformation]::VirtualScreen
    # A desktop Show Desktop action can minimize even this off-screen window.
    # SW_SHOWNOACTIVATE restores only our session without taking foreground input.
    if ([YapUiNative]::IsIconic($script:S.Handle)) { $null = [YapUiNative]::ShowWindow($script:S.Handle, 4); Invoke-Pump 300 }
    [YapUiNative+Rect]$r = New-Object YapUiNative+Rect; $null = [YapUiNative]::GetWindowRect($script:S.Handle, [ref]$r)
    for ($attempt = 0; $attempt -lt 3; $attempt++) {
        if ([YapUiNative]::IsIconic($script:S.Handle)) { $null = [YapUiNative]::ShowWindow($script:S.Handle, 4); Invoke-Pump 300 }
        $null = [YapUiNative]::SetWindowPos($script:S.Handle, [IntPtr]::Zero, $virtualScreen.Right + 64, $virtualScreen.Top, $Width, $Height, 0x14); Invoke-Pump 1200
        $null = [YapUiNative]::GetWindowRect($script:S.Handle, [ref]$r)
        if ($r.Right - $r.Left -eq $Width -and $r.Bottom - $r.Top -eq $Height) { return }
    }
    if ($r.Right - $r.Left -ne $Width -or $r.Bottom - $r.Top -ne $Height) { throw "The window is $($r.Right - $r.Left)x$($r.Bottom - $r.Top), not ${Width}x$Height" }
}

function Get-ClientSize {
    [YapUiNative+Rect]$r = New-Object YapUiNative+Rect
    $null = [YapUiNative]::GetClientRect($script:S.Handle, [ref]$r)
    [pscustomobject]@{ Width = $r.Right; Height = $r.Bottom; Dpi = [YapUiNative]::GetDpiForWindow($script:S.Handle) }
}

function Save-YapCapture([Parameter(Mandatory)][string]$Path, [IntPtr]$WindowHandle = [IntPtr]::Zero, [switch]$IncludeFrame) {
    <#
    Renders the test window's client area, then each embedded plugin editor
    (they belong to the engine process) into it at its own position, clipped
    to its visible region. Nothing else on the desktop is captured.
    #>
    Invoke-Pump 700
    $h = if ($WindowHandle -eq [IntPtr]::Zero) { $script:S.Handle } else { $WindowHandle }
    [YapUiNative+Rect]$client = New-Object YapUiNative+Rect; $null = [YapUiNative]::GetClientRect($h, [ref]$client)
    $origin = New-Object YapUiNative+Point; $null = [YapUiNative]::ClientToScreen($h, [ref]$origin)
    if ($IncludeFrame) {
        [YapUiNative+Rect]$frame = New-Object YapUiNative+Rect; $null = [YapUiNative]::GetWindowRect($h, [ref]$frame)
        $client.Right = $frame.Right - $frame.Left; $client.Bottom = $frame.Bottom - $frame.Top
        $origin.X = $frame.Left; $origin.Y = $frame.Top
    }
    $bitmap = [Drawing.Bitmap]::new([Math]::Max(1, $client.Right), [Math]::Max(1, $client.Bottom))
    $graphics = [Drawing.Graphics]::FromImage($bitmap)
    try {
        # PW_CLIENTONLY | PW_RENDERFULLCONTENT; the compositor occasionally refuses one request.
        for ($attempt = 0; $attempt -lt 5; $attempt++) {
            $dc = $graphics.GetHdc()
            try { $ok = [YapUiNative]::PrintWindow($h, $dc, $(if ($IncludeFrame) { 2 } else { 3 })) } finally { $graphics.ReleaseHdc($dc) }
            if ($ok) { break }
            Invoke-Pump 300
        }
        if (-not $ok) { throw "PrintWindow failed (error $([Runtime.InteropServices.Marshal]::GetLastWin32Error()), minimized $($script:S.App.MainWindowHandle -eq [IntPtr]::Zero))" }
        foreach ($child in (Get-PluginEditors $h)) {
            [YapUiNative+Rect]$c = New-Object YapUiNative+Rect; $null = [YapUiNative]::GetWindowRect($child.handle, [ref]$c)
            $part = [Drawing.Bitmap]::new([Math]::Max(1, $c.Right - $c.Left), [Math]::Max(1, $c.Bottom - $c.Top))
            $pg = [Drawing.Graphics]::FromImage($part)
            $pdc = $pg.GetHdc(); try { $null = [YapUiNative]::PrintWindow($child.handle, $pdc, 2) } finally { $pg.ReleaseHdc($pdc); $pg.Dispose() }
            [YapUiNative+Rect]$box = New-Object YapUiNative+Rect
            # Region kinds 2 (simple) and 3 (complex) mean the engine clipped the editor to the pane.
            $kind = [YapUiNative]::GetWindowRgnBox($child.handle, [ref]$box)
            if ($kind -lt 2) { $box.Left = 0; $box.Top = 0; $box.Right = $part.Width; $box.Bottom = $part.Height }
            $source = [Drawing.Rectangle]::FromLTRB($box.Left, $box.Top, $box.Right, $box.Bottom)
            $target = [Drawing.Rectangle]::new($c.Left - $origin.X + $box.Left, $c.Top - $origin.Y + $box.Top, $source.Width, $source.Height)
            if ($source.Width -gt 0 -and $source.Height -gt 0) { $graphics.DrawImage($part, $target, $source, [Drawing.GraphicsUnit]::Pixel) }
            $part.Dispose()
        }
        $full = [IO.Path]::GetFullPath($Path)
        New-Item -ItemType Directory -Force (Split-Path $full -Parent) | Out-Null
        $bitmap.Save($full, [Drawing.Imaging.ImageFormat]::Png)
        return $full
    } finally { $graphics.Dispose(); $bitmap.Dispose() }
}

function Assert-WithinWindow([string[]]$Ids, [string]$Context, [string[]]$Names = @(), [switch]$HorizontalOnly) {
    <# Every listed control exists and lies inside the window horizontally and vertically. #>
    Restore-YapTestWindow
    # Expanders and ScrollIntoView finish layout asynchronously. Resolve a
    # fresh peer with nonempty bounds, rather than sampling the transition.
    $elements = @($Ids | ForEach-Object {
        $key = $_
        $element = Wait-Until { $e = Find-Id $key; if ($e -and -not $e.Current.BoundingRectangle.IsEmpty -and $e.Current.BoundingRectangle.Width -gt 0) { $e } } "#$key to finish layout at $Context" 10
        [pscustomobject]@{ key = "#$key"; e = $element }
    }) + @($Names | ForEach-Object {
        $key = $_
        $element = Wait-Until { $e = Find-Name $key; if ($e -and -not $e.Current.BoundingRectangle.IsEmpty -and $e.Current.BoundingRectangle.Width -gt 0) { $e } } "$key to finish layout at $Context" 10
        [pscustomobject]@{ key = $key; e = $element }
    })
    foreach ($item in $elements) {
        Restore-YapTestWindow
        $w = $script:S.Window.Current.BoundingRectangle
        if (-not $item.e) { throw "$($item.key) is missing at $Context" }
        $b = $item.e.Current.BoundingRectangle
        if ($b.IsEmpty -or $b.Width -le 0) { throw "$($item.key) has no size at $Context" }
        if ($b.Left -lt $w.Left - 1 -or $b.Right -gt $w.Right + 1 -or (-not $HorizontalOnly -and ($b.Top -lt $w.Top - 1 -or $b.Bottom -gt $w.Bottom + 1))) {
            throw "$($item.key) at $b is outside the window $w at $Context"
        }
    }
}

Export-ModuleMember -Function * -Variable Uia, Desktop
