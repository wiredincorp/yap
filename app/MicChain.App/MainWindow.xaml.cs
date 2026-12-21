using System.Reflection;
using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Windows.Graphics;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;

namespace MicChain.App;

public sealed partial class MainWindow : Window, IPluginBridge
{
    private readonly Windows.UI.ViewManagement.UISettings _systemUi = new();
    private readonly Windows.UI.ViewManagement.AccessibilitySettings _accessibility = new();
    private UiPreferences _preferences = UiPreferences.Load(Microsoft.UI.Composition.SystemBackdrops.DesktopAcrylicController.IsSupported());
    private bool _preferencesReady;
    private bool _fillingDevices;
    private readonly CableRouting _cableRouting;
    private Func<Task>? _afterCableMenuCloses;
    private EngineConnection? _engine;
    private AudioState? _state;
    private bool _busy;
    /// <summary>The chain being edited: draft, acknowledgments, external state and replacement.</summary>
    private readonly ChainDraft _chain = new();
    private bool _showingState;
    /// <summary>Installed ASIO drivers, from engines with "asio.choice.v1".</summary>
    private IReadOnlyList<string> _asioDrivers = [];
    private bool _closed;
    private readonly CancellationTokenSource _lifetime = new();
    private readonly WindowAppearance _appearance;
    private readonly DispatcherTimer _tintSaveTimer = new() { Interval = TimeSpan.FromMilliseconds(250) };
    private bool _updatingTintControls;
    private readonly LevelMeter _input = new("Input", "InputMeter");
    private readonly LevelMeter _output = new("Output", "OutputMeter");
    private string _engineVersion = "";
    private readonly PluginLibraryView _library = new();
    private static string ScanProblemsFile => Path.Combine(Path.GetDirectoryName(UiPreferences.FilePath)!, "plugin-scan-problems.txt");
    /// <summary>Plugin folders an uninstaller left without a plugin inside.</summary>
    private static string ScanLeftoversFile => Path.Combine(Path.GetDirectoryName(UiPreferences.FilePath)!, "plugin-scan-leftovers.txt");
    private bool _scanning;
    private IReadOnlyList<string> _presetNames = [];
    private ActivePreset? _activePreset;
    private sealed record ActivePreset(string Name, bool Starter);
    private const string BuiltInPresetPrefix = "built-in:";

    public MainWindow()
    {
        InitializeComponent();
        _appearance = new WindowAppearance(this);
        _tintSaveTimer.Tick += (_,_) => { _tintSaveTimer.Stop(); SavePreferences(); };
        var settingsShortcut = new Microsoft.UI.Xaml.Input.KeyboardAccelerator
        { Key = (Windows.System.VirtualKey)0xBC /* VK_OEM_COMMA */, Modifiers = Windows.System.VirtualKeyModifiers.Control };
        settingsShortcut.Invoked += (_, e) => { OnSettingsClicked(this, new RoutedEventArgs()); e.Handled = true; };
        Root.KeyboardAccelerators.Add(settingsShortcut);
        // Window-wide shortcuts live on Root, which is the whole window. WinUI
        // would show Root's first accelerator ("Ctrl+,") as a tooltip wherever
        // the pointer rests; the yap menu's Settings item already shows it.
        Root.KeyboardAcceleratorPlacementMode = Microsoft.UI.Xaml.Input.KeyboardAcceleratorPlacementMode.Hidden;
        var escape = new Microsoft.UI.Xaml.Input.KeyboardAccelerator { Key = Windows.System.VirtualKey.Escape };
        escape.Invoked += (_, e) =>
        {
            if (_guide.IsOpen) { _guide.Close(); e.Handled = true; }
            else if (_palette.IsOpen) { _palette.Close(); e.Handled = true; }
            else if (PresetOverlay.Visibility == Visibility.Visible) { ClosePresets(restoreFocus: true); e.Handled = true; }
            else if (ActiveChainEditor.CloseBrowser()) { e.Handled = true; }
            else if (SettingsSurface.Visibility == Visibility.Visible) { OnSettingsClicked(this, new RoutedEventArgs()); LogoMenuButton.Focus(FocusState.Keyboard); e.Handled = true; }
            else if (MixerTabs.Visibility == Visibility.Visible && EffectsTab.IsChecked != true) { EffectsTab.IsChecked = true; e.Handled = true; }
            else if (_page == MixerPage.Channels && _channelsView?.ShownEditor is not null) { _channelsView.CloseEditor(); e.Handled = true; }
        };
        Root.KeyboardAccelerators.Add(escape);
        SetUpPalette();
        SetUpPages();
        SetUpHotkeys();
        SetUpSetupGuide();
        SetUpOverview();
        ExtendsContentIntoTitleBar = true;
        SetTitleBar(AppTitleBar);
        // Tall caption buttons match the 48 px toolbar that shares their row.
        AppWindow.TitleBar.PreferredHeightOption = Microsoft.UI.Windowing.TitleBarHeightOption.Tall;
        AppTitleBar.SizeChanged += (_, _) => QueueTitleBarRegions();
        foreach (var control in TitleBarControls) { control.SizeChanged += (_, _) => QueueTitleBarRegions(); }
        AppWindow.SetIcon(Path.Combine(AppContext.BaseDirectory, "Assets", "icon.ico"));
        // Before the window shows, so it opens at its saved size instead of
        // jumping to it and being laid out twice. There is no XamlRoot to ask yet.
        var dpi = GetDpiForWindow(WinRT.Interop.WindowNative.GetWindowHandle(this)) / 96.0;
        AppWindow.Resize(new SizeInt32((int)(_preferences.Width * dpi), (int)(_preferences.Height * dpi)));
        ThemeChoice.SelectedItem = _preferences.Theme;
        BackgroundChoice.SelectedItem = _preferences.Background;
        TintStrength.Value = _preferences.TintStrength;
        UpdateTintControls();
        ScaleChoice.SelectedIndex = _preferences.Scale switch { 125 => 1, 150 => 2, _ => 0 };
        if (_preferences.Preset is { Length: > 0 } preset)
        {
            var starter = preset.StartsWith(BuiltInPresetPrefix, StringComparison.Ordinal);
            var name = starter ? preset[BuiltInPresetPrefix.Length..] : preset;
            if (!starter || StarterPresets.All.Any(s => s.Name == name)) { ShowActivePreset(new(name, starter)); }
        }
        EditorChoice.SelectedItem = _preferences.Editor;
        PluginPaths.Text = _preferences.PluginPaths;
        ShowVersion();
        StartUpdates();
        InputMeterHost.Content = _input;
        SetUpGainCheck();
        OutputMeterHost.Content = _output;
        _output.TargetHelp = "Output level after processing and mute. If it stays near 0 dB, lower the gain to avoid distortion.";
        PluginLibraryHost.Content = _library;
        var catalog = PluginCatalog.Load();
        EffectsEditor.AvailablePlugins = catalog;
        _library.SetEntries(catalog);
        _library.SetProblems(ReadLines(ScanProblemsFile), ReadLines(ScanLeftoversFile));
        _library.ScanRequested += async (_, _) => await ScanPluginsAsync(everything: false);
        _ = CheckPluginFilesAsync();
        _library.AddRequested += (_, entry) =>
        {
            if (_busy || _engine is null)
            {
                ShowSettingsResult(_engine is null ? "Reconnect to add an effect." : "Wait for the current change to finish before adding an effect.");
                return;
            }
            EffectsEditor.Add(new EffectConfig { Kind = EffectKind.Plugin, Plugin = entry.ToPluginRef() });
            PluginShelf.Update(state => state.WithUsed(PluginLibrary.GroupKey(entry)));
            ShowPage(MixerPage.Effects);
            ShowMixerTab(EffectsTab);
        };
        ICableEndpoints endpoints = UiTestSession.CableEndpointsFile is { } snapshot
            ? new SimulatedCableEndpoints(snapshot)
            : new LiveCableEndpoints();
        var cableEngine = new CableEngine(this);
        _cableRouting = new(endpoints, cableEngine, cableEngine, _lifetime.Token);
        CableCard.BindRouting(_cableRouting);
        CableCard.ChooseInput = OpenInputPicker;
        CableCard.CheckHearing = CheckCableHearingAsync;
        SettingsSoundCheck.Engine = () => _engine;
        _guideSoundCheck.Engine = () => _engine;
        CableCard.DismissedRateHint = _preferences.RateHintDismissed;
        CableCard.RateHintDismissed += (_, key) => { _preferences = _preferences with { RateHintDismissed = key }; SavePreferences(); };
        CableCard.StatusChanged += (_, _) => { UpdateCableHint(); UpdateCableSwitch(); UpdateOverview(); };
        CableHint.Closed += (_, e) =>
        {
            if (e.Reason == InfoBarCloseReason.CloseButton) { _preferences = _preferences with { CableHintDismissed = true }; SavePreferences(); }
            UpdateNotices();
        };
        EffectsEditor.ListWidth = _preferences.ChainWidth;
        EffectsEditor.RoomNeeded += (_, room) => MakeRoom(room.Width, room.Height);
        EffectsEditor.ListWidthChanged += (_, width) => { _preferences = _preferences with { ChainWidth = width }; SavePreferences(); };
        // Narrow layout: opening an effect from the list shows the Editor view.
        EffectsEditor.EditRequested += (_, _) => ShowMixerTab(EditorTab);
        EffectsEditor.ScanRequested += (_, _) =>
        {
            ShowSettingsTab(PluginsTab);
            OnInspectPluginsClicked(this, new RoutedEventArgs());
        };
        // Native plugin editors are windows; hide them while a dropdown or flyout could overlap.
        foreach (var combo in new[] { CaptureDevice, RenderDevice })
        {
            combo.DropDownOpened += (_, _) => EffectsEditor.SetOverlayOpen(true);
            combo.DropDownClosed += (_, _) => EffectsEditor.SetOverlayOpen(false);
        }
        AppMenuFlyout.Opening += (_, _) => { EffectsEditor.SetOverlayOpen(true); BuildAppMenu(); };
        AppMenuFlyout.Closed += (_, _) => EffectsEditor.SetOverlayOpen(false);
        SetUpFooter();
        try
        {
            _systemUi.ColorValuesChanged += (_, _) => DispatcherQueue.TryEnqueue(() => { if (!_closed) { ApplyAppearance(); } });
            _accessibility.HighContrastChanged += (_, _) => DispatcherQueue.TryEnqueue(() => { if (!_closed) { ApplyAppearance(); } });
        }
        catch (System.Runtime.InteropServices.COMException)
        { /* Some desktop sessions lack notifications. Activation refreshes the palette. */ }
        Activated += (_,e) => { if (e.WindowActivationState != WindowActivationState.Deactivated && _preferencesReady && !_closed) { ApplyAppearance(); } };
        _preferencesReady = true;
        ApplyAppearance();
        _chain.Replaced += EffectsEditor.ShowDraft;
        EffectsEditor.DraftEdited += (_, chain) => _chain.Edit(chain);
        EffectsEditor.EditDebounced += (_, _) => { _chain.DebounceElapsed(); ApplyPendingChain(); };
        EffectsEditor.Message += (_, text) => ShowChainMessage(text);
        EffectsEditor.BrowserVisibilityChanged += OnBrowserVisibilityChanged;
        // Every Settings page is one column of the same width, centred. An explicit
        // width keeps a page whose content is narrower (Plugins) from drifting off centre.
        foreach (var (scroll, body) in new (ScrollViewer, FrameworkElement)[] { (SettingsScroll, SettingsBody), (AudioScroll, AudioSettingsBody), (HotkeysScroll, HotkeysHost), (PluginsScroll, PluginSettingsBody) })
        {
            scroll.SizeChanged += (_, e) => body.Width = Math.Max(0, Math.Min(SettingsColumnWidth, e.NewSize.Width - 32));
        }
        EffectsEditor.PluginRetryRequested += OnPluginRetryRequested;
        Root.Loaded += (_, _) =>
        {
            Root.XamlRoot.Changed += (_, _) => AdaptLayout();
            AdaptLayout();
            ResizeProbe.Arm(this, Root);
        };
        AboutScroll.SizeChanged += (_, _) => { if (Root.XamlRoot is { } xr) { AdaptAbout(xr.Size.Width / Host.ContentScale); } };
        EngineError.Closed += (_, _) => { if (!EngineError.IsOpen) { EngineError.Visibility = Visibility.Collapsed; } };
        AppWindow.Closing += OnWindowClosing;
        Closed += OnClosed;
        _ = ConnectAsync();
    }

    [System.Runtime.InteropServices.DllImport("user32.dll")]
    private static extern uint GetDpiForWindow(IntPtr window);

    private void SetTransportEnabled(bool enabled)
    {
        MonitorButton.IsEnabled = MonitorMenuButton.IsEnabled = MuteButton.IsEnabled = PlayButton.IsEnabled = enabled;
        UpdateTransport();
    }

    /// <summary>The input and output pickers: in the Routing view's part, or each in its own footer cell.</summary>
    private void SetAudioControlsEnabled(bool enabled) =>
        AudioControls.IsEnabled = InputPart.IsEnabled = OutputPart.IsEnabled = enabled;

    private async Task ConnectAsync()
    {
        if (_busy || _closed) { return; }
        _busy = true;
        SetAudioControlsEnabled(false);
        SetChainEnabled(false);
        SetTransportEnabled(false);
        try
        {
            await DisconnectAsync();
            // The first connection began before the window loaded; reconnecting starts a new one.
            var engine = await (Program.TakeEngineStart()
                ?? EngineLauncher.ConnectOrStartAsync(UiTestSession.EngineOptions, cancellationToken: _lifetime.Token));
            if (_closed) { await engine.DisposeAsync(); return; }
            _engine = engine;
            engine.DevicesChanged += OnDevicesChanged;
            engine.AudioStateChanged += OnAudioStateChanged;
            engine.AudioMetersChanged += OnAudioMetersChanged;
            engine.PluginParametersChanged += OnPluginParametersChanged;
            engine.PluginEditorChanged += OnPluginEditorChanged;
            engine.PluginEditorResized += OnPluginEditorResized;
            engine.Disconnected += OnEngineDisconnected;
            EffectsEditor.Plugins = this;
            EffectsEditor.SetEngineCapabilities(engine.Info.Capabilities);
            EffectsEditor.ReadAnalysis = snapshot => _engine?.TryReadAnalysis(snapshot) == true;
            if (_headphoneView is { } view) { view.Editor.ReadAnalysis = engine.TryReadHeadphoneAnalysis; }
            ShowDevices(await engine.ListDevicesAsync(_lifetime.Token));
            await LoadAsioDriversAsync(engine);
            var state = await engine.GetAudioStateAsync(_lifetime.Token);
            ShowState(state, true);
            _chain.Connect(state);
            _headphoneChain.Connect(state);
            ShowPresets(await engine.ListPresetsAsync(_lifetime.Token));
            _engineVersion = engine.Info.Version;
            ShowVersion();
            if (_soundboardView is { } soundboard) { _ = soundboard.EngineConnectedAsync(); }
        _channelsView?.EngineChanged();
            EngineError.IsOpen = false;
            UpdateNotices();
        }
        catch (Exception error) when (IsConnectionError(error))
        {
            await DisconnectAsync();
            if (!_closed) { ShowError(error); }
        }
        finally
        {
            _busy = false;
            RestoreEngineControls();
            QueuePendingChain();
            QueueHotkeyIntent();
        }
    }

    private async Task RunCommandAsync(Func<EngineConnection, Task> command)
    {
        if (_busy || _engine is not { } engine || _closed) { return; }
        _busy = true;
        SetAudioControlsEnabled(false);
        SetChainEnabled(false);
        SetTransportEnabled(false);
        try
        {
            EngineError.IsOpen = false;
            UpdateNotices();
            await command(engine);
        }
        catch (Exception error) when (IsConnectionError(error))
        {
            if (!_closed) { ShowError(error); }
        }
        finally
        {
            _busy = false;
            RestoreEngineControls();
            QueuePendingChain();
            QueueHotkeyIntent();
        }
    }

    private void RestoreEngineControls()
    {
        var connected = _engine is not null && !_closed;
        // Compact routing lives under the mixer surface, which is disabled
        // while the preset panel is open. Use the connection state directly.
        SetAudioControlsEnabled(connected);
        SetRoutingEnabled(connected);
        SetChainEnabled(connected);
        SetTransportEnabled(connected);
        QueueSetupGuideRefresh();
    }

    /// <summary>An edit that waited for another command, or arrived during the last chain reply, goes next.</summary>
    private void QueuePendingChain()
    {
        if ((_chain.HasPendingUpdate || _headphoneChain.HasPendingUpdate) && !_closed) { DispatcherQueue.TryEnqueue(ApplyPendingChain); }
    }

    private async void ApplyPendingChain()
    {
        var microphones = _chain.HasPendingUpdate;
        var draft = microphones ? _chain : _headphoneChain;
        if (_closed || !draft.HasPendingUpdate) { return; }
        await RunCommandAsync(async engine =>
        {
            if (await draft.ApplyAsync(chain => microphones ? engine.SetChainAsync(chain, _lifetime.Token)
                : engine.SetHeadphoneChainAsync(chain, _lifetime.Token)) is not { } state) { return; }
            _state = state;
            ShowChainMessage(string.Empty);
        });
    }

    private static bool IsConnectionError(Exception error) =>
        error is EngineException or EngineStartException or IOException or TimeoutException or OperationCanceledException;

    private void ShowError(Exception error)
    {
        var timeout = error is OperationCanceledException or TimeoutException;
        EngineError.Message = timeout ? "The engine request timed out. Reconnect to try again." : error.Message;
        ReconnectButton.Visibility = _engine is null || timeout ? Visibility.Visible : Visibility.Collapsed;
        EngineError.Visibility = Visibility.Visible;
        EngineError.IsOpen = true;
        QueueSetupGuideRefresh();
    }

    /// <summary>The notice area takes space only while something is shown.</summary>
    private const double SettingsColumnWidth = 720;

    private void UpdateNotices()
    {
        var compact = _layoutMode is { Tabs: true, Short: true } && RoutingTab.IsChecked != true;
        var shortHint = compact && CableHint.IsOpen && _page == MixerPage.Effects;
        CableHint.Visibility = compact ? Visibility.Collapsed : Visibility.Visible;
        CompactCableHint.Visibility = shortHint ? Visibility.Visible : Visibility.Collapsed;
        var any = AudioProblemBar.IsOpen || PluginsPaused.IsOpen || shortHint || (!compact && CableHint.IsOpen);
        Notices.Visibility = any && _page != MixerPage.Headphones && !ActiveChainEditor.IsBrowserOpen ? Visibility.Visible : Visibility.Collapsed;
    }

    private void OnBrowserVisibilityChanged(object? sender, EventArgs args)
    {
        UpdateMixerTabs();
        UpdateNotices();
        UpdateFooterPresets();
    }

    private void UpdateMixerTabs()
    {
        MixerTabs.Visibility = _layoutMode?.Tabs == true && HasLocalTabs && !ActiveChainEditor.IsBrowserOpen
            ? Visibility.Visible : Visibility.Collapsed;
    }

    /// <summary>
    /// Until yap sends to a virtual cable, no other app can hear it. Say so on
    /// the mixer, once, with the way to fix it; the user can dismiss it for good.
    /// </summary>
    private void UpdateCableHint()
    {
        var show = CableSetup.ShowMixerHint(_engine is not null, _preferences.CableHintDismissed,
            UiTestSession.ShowsMachineNotices, CableCard.Status);
        if (CableHint.IsOpen != show) { CableHint.IsOpen = show; UpdateFooterPresets(); }
        UpdateNotices();
    }

    private void OnCableHintClicked(object sender, RoutedEventArgs e) => ShowCableSettings();

    /// <summary>Opens Settings › Audio scrolled to the virtual microphone card.</summary>
    private void ShowCableSettings()
    {
        ShowSettingsTab(AudioTab);
        // The page may be laid out only after the section switch settles, so
        // lay it out first and scroll to where the card actually is.
        void Scroll(int attempt)
        {
            DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
            {
                if (_closed || SettingsSurface.Visibility != Visibility.Visible) { return; }
                AudioScroll.UpdateLayout();
                if (AudioScroll.Visibility != Visibility.Visible || VirtualMicCard.ActualHeight <= 0)
                {
                    if (attempt < 5) { Scroll(attempt + 1); }
                    return;
                }
                var top = VirtualMicCard.TransformToVisual(AudioSettingsBody).TransformPoint(default).Y;
                // Keep the group's label above the card in view.
                AudioScroll.ChangeView(null, Math.Max(0, top - 40), null, true);
            });
        }
        Scroll(0);
    }

    private string? CurrentRenderId => _state?.Streams?.Render.DeviceId ?? _state?.Settings.RenderDeviceId;
    /// <summary>Windows' default microphone, from the last device list; what "Windows default" Input means.</summary>
    private string? _defaultCaptureId;

    /// <summary>Tells the cable card what the engine does: where it sends, what it listens to, and whether that works.</summary>
    private void UpdateCableAudio()
    {
        if (_state is not { } state) { CableCard.SetAudio(_engine is not null, null, false, false); return; }
        // The open stream's device covers "Windows default" as well as an explicit choice.
        var input = state.Streams?.Capture.DeviceId ?? state.Settings.CaptureDeviceId ?? _defaultCaptureId;
        CableCard.SetAudio(_engine is not null, CurrentRenderId, state.Status != AudioStatus.Stopped, state.Settings.Muted,
            input, state.Status == AudioStatus.Stopped ? null : state.Error, state.Streams, state.Settings.LowLatency);
    }

    /// <summary>Tells both sound check panels whether audio runs, which a check needs.</summary>
    private void UpdateSoundChecks()
    {
        var running = _engine is not null && _state?.Status == AudioStatus.Running;
        SettingsSoundCheck.SetAudio(running);
        _guideSoundCheck.SetAudio(running);
    }

    /// <summary>Back to the mixer with the Input list open: the footer's microphone menu in wide windows.</summary>
    private void OpenInputPicker()
    {
        ShowPage(MixerPage.Effects);
        if (_layoutMode is { Tabs: false } && MicStatusButton.Visibility == Visibility.Visible)
        {
            DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
            {
                MicStatusButton.Focus(FocusState.Programmatic);
                MicStatusButton.Flyout.ShowAt(MicStatusButton);
            });
            return;
        }
        ShowPage(MixerPage.Effects);
        ShowMixerTab(RoutingTab);
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
        {
            CaptureDevice.Focus(FocusState.Programmatic);
            CaptureDevice.IsDropDownOpen = true;
        });
    }

    /// <summary>The switcher beside Output names the cable in use and turns accent while other apps hear yap.</summary>
    private string CableStatusText() => CableCard.Status switch
    {
        { Working: true, Cable: { } cable } => $"Virtual microphone: other apps hear yap through {cable.Name}",
        { Stage: CableStage.Routed, Cable: { } cable } => $"Virtual microphone: {cable.Name} needs attention",
        { Stage: CableStage.NoCable } => "Virtual microphone: no cable installed",
        _ => "Virtual microphone: not in use",
    };

    private void UpdateCableSwitch()
    {
        var status = CableCard.Status;
        var text = CableStatusText();
        ShowStreamStatus();
        ToolTipService.SetToolTip(CableSwitch, text);
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(CableSwitch, text);
        ShowDot(CableSwitchDot, status switch
        {
            { Working: true } => FooterTone.Good,
            { Stage: CableStage.Routed } => FooterTone.Caution,
            _ => FooterTone.Off,
        });
    }

    /// <summary>
    /// A status dot in the audio status colours: running, needs attention,
    /// broken; an empty ring while off.
    /// </summary>
    private static void ShowDot(Microsoft.UI.Xaml.Shapes.Ellipse ring, FooterTone tone)
    {
        Windows.UI.Color? color = tone switch
        {
            FooterTone.Good => Windows.UI.Color.FromArgb(255, 166, 255, 0),
            FooterTone.Caution => Windows.UI.Color.FromArgb(255, 255, 196, 0),
            FooterTone.Problem => Windows.UI.Color.FromArgb(255, 232, 72, 85),
            _ => null,
        };
        if (color is { } dot) { ring.Fill = ring.Stroke = new SolidColorBrush(dot); }
        else
        {
            ring.Fill = null;
            ring.Stroke = (Brush)Application.Current.Resources["TextFillColorTertiaryBrush"];
        }
    }

    private async Task SwitchCableAsync(Cable cable)
    {
        var change = await _cableRouting.UseAsync(cable);
        // Choosing the cable in use again leads to its checklist when something needs attention.
        if (change.Outcome == CableOutcome.AlreadyInUse)
        {
            if (CableCard.Status is not { Working: true }) { ShowCableSettings(); }
            return;
        }
        // The card shows what went wrong and offers the fixes.
        await CableCard.PresentResultAsync(change.Problem, changedWindows: true);
        if (change.Outcome == CableOutcome.Failed) { ShowCableSettings(); }
    }

    private string DeviceName(string? id) =>
        ((IEnumerable<DeviceChoice>?)RenderDevice.ItemsSource)?.FirstOrDefault(choice => choice.Id == id)?.Name
        ?? (id is null ? "Windows default" : "the previous output");

    private async Task StopCableAsync()
    {
        var change = await _cableRouting.StopAsync();
        await CableCard.PresentResultAsync(change.Problem);
        if (change.Problem is not null) { ShowCableSettings(); }
    }

    /// <summary>
    /// Opens Settings at one tab. A SelectorBar that was collapsed until now
    /// drops a selection made before its first layout, and keeps the item
    /// marked selected in XAML, so the selection is made again after layout.
    /// </summary>
    private void ShowSettingsTab(SelectorBarItem tab)
    {
        if (SettingsSurface.Visibility != Visibility.Visible) { OnSettingsClicked(this, new RoutedEventArgs()); }
        void Select()
        {
            foreach (var item in SettingsTabs.Items) { item.IsSelected = item == tab; }
            SettingsTabs.SelectedItem = tab;
        }
        Select();
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
        {
            if (SettingsSurface.Visibility == Visibility.Visible) { Select(); }
        });
    }

    /// <summary>The live engine and saved preferences behind cable routing.</summary>
    private sealed class CableEngine(MainWindow window) : ICableEngine, ICableMemory
    {
        public string? Output => window.CurrentRenderId;

        public string? OutputBeforeCable
        {
            get => window._preferences.OutputBeforeCable;
            set { window._preferences = window._preferences with { OutputBeforeCable = value }; window.SavePreferences(); }
        }

        public async Task<bool> RunAsync(Func<ICableEngineSession, Task> steps)
        {
            var done = false;
            await window.RunCommandAsync(async engine =>
            {
                if (window._state is not { } current) { return; }
                var session = new Session(engine, current.Settings, window._lifetime.Token);
                try { await steps(session); }
                finally { if (session.Last is { } state) { window.ShowState(state, true); } }
                done = true;
            });
            return done;
        }

        private sealed class Session(EngineConnection engine, AudioSettings settings, CancellationToken token) : ICableEngineSession
        {
            public AudioSettings Settings => settings;
            public AudioState? Last { get; private set; }
            public async Task<AudioState> ConfigureAsync(AudioConfiguration configuration) =>
                Last = await engine.ConfigureAudioAsync(configuration, token);
            public async Task<AudioState> StartAsync() => Last = await engine.StartAudioAsync(token);
        }
    }

    /// <summary>App and engine versions appear in About and the status tooltip.</summary>
    private void ShowVersion()
    {
        // The informational version keeps a pre-release suffix such as "-alpha.1";
        // drop the "+<commit>" build metadata the SDK appends.
        var app = typeof(App).Assembly
            .GetCustomAttribute<AssemblyInformationalVersionAttribute>()?
            .InformationalVersion.Split('+')[0]
            ?? typeof(App).Assembly.GetName().Version?.ToString(3)
            ?? "unknown";
        var connected = _engine is not null && _engineVersion.Length > 0;
        AboutVersion.Text = connected && _engineVersion != app ? $"v{app} · engine {_engineVersion}" : $"v{app}";
        UpdateAudioStatus();
    }

    private void UpdateAudioStatus()
    {
        var headphoneStatus = _state?.Headphones?.Status;
        var status = _engine is null ? "Audio engine disconnected" : _state?.Status switch
        {
            AudioStatus.Running => "Audio running",
            AudioStatus.Recovering => "Reconnecting audio…",
            _ when headphoneStatus == AudioStatus.Running => "Headphones running",
            _ when headphoneStatus == AudioStatus.Recovering => "Waiting for headphone routing",
            _ => "Audio stopped",
        };
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(LogoTile, status);
        ToolTipService.SetToolTip(LogoMenuButton, string.IsNullOrEmpty(_engineVersion) ? $"yap menu · {status}" : $"yap menu · {status} · engine {_engineVersion}");
        var active = _state?.Status == AudioStatus.Stopped ? headphoneStatus : _state?.Status;
        ShowLogoStatus(_engine is null ? AudioStatus.Stopped : active ?? AudioStatus.Stopped);
    }

    /// <summary>
    /// The logo's tile is the audio status: the accent while audio runs, amber
    /// while it reconnects, and white (with a hairline, for light themes) while
    /// it is stopped or the engine is away.
    /// </summary>
    private void ShowLogoStatus(AudioStatus status)
    {
        var (fill, stroke) = status switch
        {
            AudioStatus.Running => (Windows.UI.Color.FromArgb(255, 166, 255, 0), Windows.UI.Color.FromArgb(0, 0, 0, 0)),
            AudioStatus.Recovering => (Windows.UI.Color.FromArgb(255, 255, 196, 0), Windows.UI.Color.FromArgb(0, 0, 0, 0)),
            _ => (Windows.UI.Color.FromArgb(255, 255, 255, 255), Windows.UI.Color.FromArgb(0x33, 0, 0, 0)),
        };
        if (LogoTile.Background is not SolidColorBrush current || current.Color != fill) { LogoTile.Background = new SolidColorBrush(fill); }
        if (LogoTile.BorderBrush is not SolidColorBrush edge || edge.Color != stroke) { LogoTile.BorderBrush = new SolidColorBrush(stroke); }
    }

    private AudioConfiguration Configuration()
    {
        var engineOptions = SupportsEngineOptions(_engine);
        var (captureChannel, inputChannels) = SelectedInputChannels();
        return new(
            CaptureDevice.SelectedValue as string, RenderDevice.SelectedValue as string,
            captureChannel,
            double.IsFinite(GainDb.Value) ? (float)GainDb.Value : 0, MuteButton.IsChecked == true, LowLatency.IsOn, MonitorButton.IsChecked == true, MonitorDevice.SelectedValue as string,
            ExclusiveCapture.IsOn, ExclusiveRender.IsOn, Asio.IsOn,
            engineOptions ? SelectedEnginePreset() : null,
            engineOptions && double.IsFinite(MarginMs.Value) ? (float)Math.Clamp(MarginMs.Value, 0, 50) : null,
            engineOptions ? (CableDelayChoice.SelectedIndex == 1 ? CableDelay.Measure : CableDelay.Estimate) : null,
            AsioDriver: SupportsAsioChoice(_engine) ? AsioDriverChoice.SelectedValue as string ?? AudioNotices.AutomaticAsio : null,
            AsioLongBuffer: SupportsAsioChoice(_engine) ? AsioLongBuffer.IsOn : null,
            InputChannels: inputChannels,
            GainLock: SupportsGainLock(_engine) ? GainLock.IsOn : null,
            AsioBuffer: SupportsAsioBuffer(_engine) ? SelectedAsioBuffer() ?? _state?.Settings.AsioBuffer : null,
            MonitorTap: SupportsMonitorTap(_engine) ? MonitorTapChoice.At(MonitorTapChoiceBox.SelectedIndex) : null);
    }

    /// <summary>Engines with "audio.monitorTap.v1" can feed the monitor from earlier in the chain.</summary>
    private static bool SupportsMonitorTap(EngineConnection? engine) =>
        engine?.Info.Capabilities?.Contains("audio.monitorTap.v1") == true;

    /// <summary>
    /// Shows the monitor setting to engines that have it, and what the chosen one trades
    /// for the chain as it runs now.
    /// </summary>
    private void ShowMonitorTap()
    {
        MonitorTapRow.Visibility = SupportsMonitorTap(_engine) ? Visibility.Visible : Visibility.Collapsed;
        if (MonitorTapChoiceBox.ItemsSource is null)
        {
            // Filling the list is not a user change.
            var filling = _fillingDevices;
            _fillingDevices = true;
            try
            {
                MonitorTapChoiceBox.ItemsSource = MonitorTapChoice.Choices.Select(choice => choice.Label).ToList();
                MonitorTapChoiceBox.SelectedIndex = MonitorTapChoice.IndexOf(_state?.Settings.MonitorTap ?? MonitorTap.FullChain);
            }
            finally { _fillingDevices = filling; }
        }
        var tap = MonitorTapChoice.At(MonitorTapChoiceBox.SelectedIndex);
        MonitorTapStatus.Text = MonitorTapChoice.Describe(tap, _state?.Settings.Chain, _state?.Plugins, _state?.Streams?.SampleRate);
    }

    private void OnMonitorTapChanged(object sender, SelectionChangedEventArgs e)
    {
        ShowMonitorTap();
        AutoApplyAudio();
    }

    /// <summary>Engines with "audio.gainLock.v1" can hold the Windows level of the input.</summary>
    private static bool SupportsGainLock(EngineConnection? engine) =>
        engine?.Info.Capabilities?.Contains("audio.gainLock.v1") == true;

    /// <summary>Shows the gain lock switch to engines that have it, and what it holds.</summary>
    private void ShowGainLock()
    {
        GainLockRow.Visibility = SupportsGainLock(_engine) ? Visibility.Visible : Visibility.Collapsed;
        var settings = _state?.Settings;
        var lockState = _state?.GainLock;
        var inputId = lockState?.DeviceId;
        var inputName = inputId is null ? null : _devices.Devices.FirstOrDefault(device => device.Id == inputId)?.Name;
        var text = settings is null ? string.Empty : AudioNotices.GainLockStatus(settings, lockState, inputName);
        GainLockStatus.Text = text;
        GainLockStatus.Visibility = text.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    /// <summary>Engines with "audio.engine.v1" take a preset, a safety margin and a cable delay mode.</summary>
    private static bool SupportsEngineOptions(EngineConnection? engine) =>
        engine?.Info.Capabilities?.Contains("audio.engine.v1") == true;

    private EnginePreset SelectedEnginePreset() =>
        EnginePresetChoice.SelectedIndex == 1 ? EnginePreset.Custom : EnginePreset.Auto;

    private void OnEnginePresetChanged(object sender, SelectionChangedEventArgs e)
    {
        UpdateEngineControls();
        AutoApplyAudio();
    }

    // Settings › Audio applies each change as it is made; there is no Apply button.
    private void OnAudioSettingChanged(object sender, SelectionChangedEventArgs e) => AutoApplyAudio();
    private void OnAudioToggled(object sender, RoutedEventArgs e) => AutoApplyAudio();
    private void OnAudioNumberChanged(NumberBox sender, NumberBoxValueChangedEventArgs e)
    {
        if (double.IsNaN(e.NewValue) || e.NewValue == e.OldValue) { return; }
        AutoApplyAudio();
    }

    /// <summary>
    /// Sends the Settings controls' configuration shortly after a user change. Changes
    /// made while showing the engine's state, filling device lists or mirroring the
    /// Routing view (which applies its own) are not user changes.
    /// </summary>
    private void AutoApplyAudio()
    {
        if (!_preferencesReady || _showingState || _fillingDevices || _mirroringRouting || _engine is null) { return; }
        QueueRoutingApply(TimeSpan.FromMilliseconds(80));
    }

    /// <summary>
    /// Auto hides the options it ignores and says what it runs instead. An engine without
    /// presets shows the options it has, as before.
    /// </summary>
    private void UpdateEngineControls()
    {
        var presets = SupportsEngineOptions(_engine);
        var auto = presets && SelectedEnginePreset() == EnginePreset.Auto;
        EnginePresetRow.Visibility = presets ? Visibility.Visible : Visibility.Collapsed;
        EngineCustomDivider.Visibility = presets ? Visibility.Visible : Visibility.Collapsed;
        EngineSummary.Visibility = auto ? Visibility.Visible : Visibility.Collapsed;
        EngineSummary.Text = auto ? EngineSummaryText(_state?.Streams) : string.Empty;
        ToolTipService.SetToolTip(EngineSummary, auto
            ? "yap picks the smallest buffers your devices keep up with, uses the input's ASIO driver when it has one, and keeps 1 ms in reserve. Nothing is taken exclusively, so other apps keep your devices."
            : null);
        EngineCustom.Visibility = auto ? Visibility.Collapsed : Visibility.Visible;
        EngineTuning.Visibility = presets ? Visibility.Visible : Visibility.Collapsed;
        AsioLongBufferRow.Visibility = SupportsAsioChoice(_engine) ? Visibility.Visible : Visibility.Collapsed;
        ShowAsioBuffer(_state, select: false);
        UpdateGainCheck();
        ShowGainLock();
        ShowMonitorTap();
        SyncRouting();
    }

    /// <summary>Concise technical summary of what the Auto engine preset runs.</summary>
    internal static string EngineSummaryText(PassthroughInfo? streams) =>
        "Smallest shared buffer · Auto ASIO · 1 ms reserve" +
        (streams?.Render.CableRecording is not null ? " · Estimated cable delay" : string.Empty);

    private void ShowDevices(DeviceList list)
    {
        _devices = list;
        QueueSetupGuideRefresh();
        _headphoneView?.ShowDevices(list);
        _channelsView?.ShowDevices(list);
        UpdateFooterHeadphones();
        _fillingDevices = true;
        try
        {
            FillDevices(CaptureDevice, list, DataFlow.Capture, _state?.Settings.CaptureDeviceId, _state?.Settings.CaptureDeviceName);
            FillDevices(RenderDevice, list, DataFlow.Render, _state?.Settings.RenderDeviceId, _state?.Settings.RenderDeviceName);
            FillDevices(MonitorDevice, list, DataFlow.Render, _state?.Settings.MonitorDeviceId, _state?.Settings.MonitorDeviceName);
        }
        finally { _fillingDevices = false; }
        _defaultCaptureId = list.Devices.FirstOrDefault(device => device.Flow == DataFlow.Capture && device.IsDefault)?.Id;
        ShowGainLock();
        SyncRouting();
        UpdateCableAudio();
        // A cable that was just installed or turned on shows up as a device change.
        _ = CableCard.RefreshAsync();
    }

    private static void FillDevices(Microsoft.UI.Xaml.Controls.ComboBox combo, DeviceList list, DataFlow flow, string? configured, string? savedName)
    {
        var selected = combo.SelectedValue as string ?? configured;
        var device = list.Devices.FirstOrDefault(d => d.Flow == flow && d.IsDefault);
        var choices = new List<DeviceChoice> { new(null, flow != DataFlow.Capture || device is null ? "Windows default" : $"Windows default · {device.Name}") };
        choices.AddRange(list.Devices.Where(d => d.Flow == flow).OrderBy(d => d.Name).Select(d => new DeviceChoice(d.Id, d.Name)));
        if (selected is not null && !choices.Any(d => d.Id == selected)) { choices.Add(new(selected, AudioNotices.Unavailable(selected == configured ? savedName : null))); }
        combo.ItemsSource = choices;
        combo.SelectedIndex = Math.Max(0, choices.FindIndex(d => d.Id == selected));
    }

    private void ShowState(AudioState state, bool updateControls)
    {
        _state = state;
        QueueSetupGuideRefresh();
        UpdateCableAudio();
        UpdateSoundChecks();
        UpdateOverview();
        EffectsEditor.ActiveSampleRate = state.Streams?.SampleRate;
        _chain.Observe(state);
        _headphoneChain.Observe(state);
        _headphoneView?.ShowState(state, _engine is not null);
        _channelsView?.ShowState(state);
        UpdateFooterHeadphones();
        EffectsEditor.ShowPluginStatus(state, SupportsPluginRetry(_engine));
        PluginsPaused.IsOpen = state.PluginsSuspended is not null;
        PluginsPaused.Message = state.PluginsSuspended ?? string.Empty;
        UpdateAudioStatus();
        var problem = AudioNotices.Problem(state);
        AudioProblemBar.Message = problem?.Message ?? string.Empty;
        AudioProblemBar.IsOpen = problem is not null;
        AudioProblemBar.Severity = problem?.IsError == true ? InfoBarSeverity.Error : InfoBarSeverity.Warning;
        UpdateNotices();
        UpdateTransport();
        if (state.Streams is { } streams)
        {
            ShowStreamStatus();
            var fullNotes = AudioNotices.StreamNotes(streams);
            AsioStatus.Text = AudioNotices.CompactStreamStatus(streams);
            AsioStatusPill.Visibility = AsioStatus.Text.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
            ToolTipService.SetToolTip(AsioStatusPill, fullNotes.Length > 0 ? fullNotes : null);
            ShowAsioActions(state);
        }
        else
        {
            AsioStatusPill.Visibility = Visibility.Collapsed;
            ShowAsioActions(state);
            _latencyMs = null;
            _dropouts = null;
            ShowStreamStatus();
            _input.Reset();
            _output.Reset();
        }
        if (!updateControls) { UpdateEngineControls(); return; }
        _showingState = true;
        try
        {
            SelectDevice(CaptureDevice, state.Settings.CaptureDeviceId, state.Settings.CaptureDeviceName);
            SelectDevice(RenderDevice, state.Settings.RenderDeviceId, state.Settings.RenderDeviceName);
            SelectDevice(MonitorDevice, state.Settings.MonitorDeviceId, state.Settings.MonitorDeviceName);
            ShowInputChannels(state.Settings);
            GainDb.Value = state.Settings.GainDb;
            LowLatency.IsOn = state.Settings.LowLatency;
            ExclusiveCapture.IsOn = state.Settings.ExclusiveCapture;
            ExclusiveRender.IsOn = state.Settings.ExclusiveRender;
            Asio.IsOn = state.Settings.Asio;
            AsioLongBuffer.IsOn = state.Settings.AsioLongBuffer;
            GainLock.IsOn = state.Settings.GainLock;
            ShowMonitorTap();
            MonitorTapChoiceBox.SelectedIndex = MonitorTapChoice.IndexOf(state.Settings.MonitorTap);
            FillAsioDrivers(state.Settings.AsioDriver);
            ShowAsioBuffer(state, select: true);
            EnginePresetChoice.SelectedIndex = state.Settings.EnginePreset == EnginePreset.Custom ? 1 : 0;
            MarginMs.Value = state.Settings.MarginMs;
            CableDelayChoice.SelectedIndex = state.Settings.CableDelay == CableDelay.Measure ? 1 : 0;
            MuteButton.IsChecked = state.Settings.Muted;
            MonitorButton.IsChecked = state.Settings.MonitorEnabled;
        }
        finally { _showingState = false; }
        UpdateEngineControls();
        ShowStreamStatus();
    }

    private static void SelectDevice(Microsoft.UI.Xaml.Controls.ComboBox combo, string? id, string? savedName)
    {
        var choices = ((IEnumerable<DeviceChoice>?)combo.ItemsSource)?.ToList() ?? [];
        if (id is not null && !choices.Any(d => d.Id == id))
        {
            choices.Add(new(id, AudioNotices.Unavailable(savedName)));
            combo.ItemsSource = choices;
        }
        combo.SelectedIndex = Math.Max(0, choices.FindIndex(d => d.Id == id));
    }

    private void OnDevicesChanged(object? sender, DeviceList list) => DispatcherQueue.TryEnqueue(() =>
    {
        if (!_closed && ReferenceEquals(sender, _engine)) { ShowDevices(list); }
    });

    private void OnAudioStateChanged(object? sender, AudioState state) => DispatcherQueue.TryEnqueue(() =>
    {
        if (!_closed && ReferenceEquals(sender, _engine)) { ShowState(state, !_busy); }
    });

    private void OnPluginParametersChanged(object? sender, PluginParametersChanged change) => DispatcherQueue.TryEnqueue(() =>
    {
        if (!_closed && ReferenceEquals(sender, _engine)) { EffectsEditor.ApplyPluginParameters(change); }
    });

    private void OnPluginEditorChanged(object? sender, PluginEditorChanged change) => DispatcherQueue.TryEnqueue(() =>
    {
        if (!_closed && ReferenceEquals(sender, _engine)) { EffectsEditor.SetPluginEditorOpen(change.Id, change.Open, change.Embedded); }
    });

    private void OnPluginEditorResized(object? sender, PluginEditorResized change) => DispatcherQueue.TryEnqueue(() =>
    {
        if (!_closed && ReferenceEquals(sender, _engine)) { EffectsEditor.ResizePluginEditor(change.Id, change.Width, change.Height); }
    });

    private void SetChainEnabled(bool enabled)
    {
        ChainControls.IsEnabled = enabled;
        _headphoneView?.SetControlsEnabled(enabled);
        PresetChoice.IsEnabled = PresetMenu.IsEnabled = enabled;
        SavePresetButton.IsEnabled = ImportPresetButton.IsEnabled = enabled;
        UpdatePresetActions();
    }

    private DispatcherTimer? _messageTimer;

    /// <summary>
    /// Shows a short message in the title bar, after the logo. It fades after a
    /// few seconds, longer for longer text; an empty text hides it now.
    /// </summary>
    private void ShowChainMessage(string text)
    {
        _messageTimer?.Stop();
        if (string.IsNullOrEmpty(text)) { Motion.FadeTo(TitleMessage, 0, Motion.Fast); return; }
        ChainMessage.Text = text;
        Motion.FadeTo(TitleMessage, 1, Motion.Fast);
        if (_messageTimer is null)
        {
            _messageTimer = new DispatcherTimer();
            _messageTimer.Tick += (_, _) => { _messageTimer.Stop(); Motion.FadeTo(TitleMessage, 0, Motion.Medium); };
        }
        _messageTimer.Interval = TimeSpan.FromSeconds(Math.Clamp(3 + text.Length * 0.06, 4, 10));
        _messageTimer.Start();
    }

    /// <summary>The cable card's "Discord can hear you" check, for engines that can listen to a cable.</summary>
    private async Task<CableHearing?> CheckCableHearingAsync(CancellationToken token)
    {
        if (_engine is not { } engine || engine.Info.Capabilities?.Contains("cable.check.v1") != true) { return null; }
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(token, _lifetime.Token);
        return await engine.CheckCableAsync(linked.Token);
    }

    /// <summary>Shows in the plugin library what each plugin did the first time it loaded.</summary>
    private async Task RefreshPluginCompatibilityAsync()
    {
        if (_engine is not { } engine || engine.Info.Capabilities?.Contains("plugins.compat.v1") != true) { return; }
        try { _library.SetCompatibility(await engine.GetPluginCompatibilityAsync(_lifetime.Token)); }
        catch (Exception e) when (e is EngineException or IOException or OperationCanceledException or ObjectDisposedException) { }
    }

    /// <summary>
    /// Copies a plain-text description of the setup (devices, formats, buffers, underruns,
    /// plugins) for a bug report. It holds no audio, and nothing is sent anywhere.
    /// </summary>
    private async void OnCopyDiagnosticsClicked(object sender, RoutedEventArgs e)
    {
        var app = typeof(MainWindow).Assembly.GetName().Version?.ToString(3) ?? "unknown";
        string text;
        if (_engine is { } engine && engine.Info.Capabilities?.Contains("diagnostics.v1") == true)
        {
            try { text = await engine.GetDiagnosticsAsync(_lifetime.Token); }
            catch (Exception error) when (error is EngineException or IOException or OperationCanceledException or ObjectDisposedException)
            {
                DiagnosticsStatus.Text = $"Could not get diagnostics: {error.Message}";
                DiagnosticsStatus.Visibility = Visibility.Visible;
                return;
            }
        }
        else { text = "yap diagnostics\nThe audio engine is not connected, so devices and buffers are unknown."; }
        var package = new Windows.ApplicationModel.DataTransfer.DataPackage();
        package.SetText($"{text.TrimEnd()}\n\nApp {app}\n");
        try
        {
            Windows.ApplicationModel.DataTransfer.Clipboard.SetContent(package);
            DiagnosticsStatus.Text = "Diagnostics copied. Paste them into your report; nothing was sent.";
            DiagnosticsStatus.Visibility = Visibility.Visible;
        }
        catch (Exception error) when (error is System.Runtime.InteropServices.COMException or UnauthorizedAccessException)
        {
            DiagnosticsStatus.Text = $"Could not use the clipboard: {error.Message}";
            DiagnosticsStatus.Visibility = Visibility.Visible;
        }
    }

    private void ShowSettingsResult(string text)
    {
        SettingsResult.Text = text;
        SettingsResult.Visibility = text.Length == 0 ? Visibility.Collapsed : Visibility.Visible;
    }

    private async void OnResumePluginsClicked(object sender, RoutedEventArgs e) => await RunCommandAsync(async engine =>
    {
        ShowState(await engine.ResumePluginsAsync(_lifetime.Token), false);
        ShowChainMessage("Plugins resumed.");
    });

    private EngineConnection Engine => _engine ?? throw new IOException("The audio engine is not connected.");

    private static bool SupportsPluginRetry(EngineConnection? engine) =>
        engine?.Info.Capabilities?.Contains("plugins.quarantine.v1") == true;

    private async void OnPluginRetryRequested(object? sender, string id) => await RunCommandAsync(async engine =>
    {
        if (!SupportsPluginRetry(engine)) { return; }
        var state = await engine.RetryPluginAsync(id, _lifetime.Token);
        if (_closed || !ReferenceEquals(engine, _engine)) { return; }
        ShowState(state, false);
        var plugin = state.Plugins?.FirstOrDefault(plugin => plugin.Id == id);
        var name = state.Settings.Chain?.Effects.FirstOrDefault(effect => effect.Plugin?.Id == id)?.Plugin?.Name ?? "Plugin";
        ShowChainMessage(plugin switch
        {
            { Quarantined: true } => plugin.Error ?? $"{name} is still stopped after a crash.",
            { Loaded: true } => $"{name} loaded again.",
            _ => plugin?.Error ?? $"{name} could not be loaded.",
        });
    });

    Task<IReadOnlyList<PluginParameter>> IPluginBridge.ParametersAsync(string id) => Engine.GetPluginParametersAsync(id, _lifetime.Token);

    Task<string> IPluginBridge.SetParameterAsync(string id, uint parameter, double value) =>
        Engine.SetPluginParameterAsync(id, parameter, value, _lifetime.Token);

    async Task IPluginBridge.OpenEditorAsync(string id)
    {
        var engine = Engine;
        // The plugin window belongs to the engine process; let it come to the front.
        AllowSetForegroundWindow(engine.Info.Pid);
        await engine.OpenPluginEditorAsync(id, _lifetime.Token);
        WindowAppearance.ApplyPluginCaptions(engine.Info.Pid, _preferences, Root.ActualTheme == ElementTheme.Light, HighContrast);
    }

    async Task IPluginBridge.CloseEditorAsync(string id) => await Engine.ClosePluginEditorAsync(id, _lifetime.Token);

    async Task IPluginBridge.CloseEmbeddedEditorAsync(string id) => await Engine.ClosePluginEditorAsync(id, _lifetime.Token, embeddedOnly: true);

    nint IPluginBridge.WindowHandle => WinRT.Interop.WindowNative.GetWindowHandle(this);

    Task<PluginEditorSize> IPluginBridge.EmbedEditorAsync(string id, int x, int y) =>
        Engine.EmbedPluginEditorAsync(id, WinRT.Interop.WindowNative.GetWindowHandle(this), x, y, _lifetime.Token);

    Task<PluginEditorSize> IPluginBridge.ResizeEditorAsync(string id, int width, int height) =>
        Engine.ResizePluginEditorAsync(id, width, height, _lifetime.Token);

    async Task IPluginBridge.PlaceEditorAsync(string id, int x, int y, Windows.Foundation.Rect clip, bool visible) =>
        await Engine.PlacePluginEditorAsync(id, x, y, (int)clip.X, (int)clip.Y, (int)clip.Width, (int)clip.Height, visible, _lifetime.Token);

    [System.Runtime.InteropServices.DllImport("user32.dll")]
    [return: System.Runtime.InteropServices.MarshalAs(System.Runtime.InteropServices.UnmanagedType.Bool)]
    private static extern bool AllowSetForegroundWindow(uint processId);

    private readonly object _meterLock = new();
    private AudioMeters? _pendingMeters;
    private object? _meterSender;

    // Only one dispatcher callback can be waiting. Preserve short peaks while the
    // UI is busy, but take latency and cumulative dropout counts from the newest packet.
    private void OnAudioMetersChanged(object? sender, AudioMeters meters)
    {
        if (_inTray) { return; }
        lock (_meterLock)
        {
            var pending = _pendingMeters;
            if (pending is { Running: true } && meters.Running && ReferenceEquals(_meterSender, sender))
            {
                meters = meters with
                {
                    InputPeak = Math.Max(pending.InputPeak, meters.InputPeak),
                    OutputPeak = Math.Max(pending.OutputPeak, meters.OutputPeak),
                };
            }
            _meterSender = sender;
            _pendingMeters = meters;
            if (pending is null && !DispatcherQueue.TryEnqueue(ShowPendingMeters)) { _pendingMeters = null; }
        }
    }

    private void ShowPendingMeters()
    {
        object? sender;
        AudioMeters meters;
        lock (_meterLock)
        {
            sender = _meterSender;
            meters = _pendingMeters!;
            _pendingMeters = null;
            _meterSender = null;
        }
        if (_inTray) { return; }
        RenderMeters(sender, meters);
    }

    private void RenderMeters(object? sender, AudioMeters meters)
    {
        if (_closed || !ReferenceEquals(sender, _engine) || !meters.Running || _state?.Status != AudioStatus.Running) { return; }
        _input.Push(20 * Math.Log10(Math.Max(meters.InputPeak, 1e-7)));
        PushSetupGuideMeter(meters.InputPeak);
        _channelsView?.PushMicPeak((float)meters.InputPeak);
        _output.Push(20 * Math.Log10(Math.Max(meters.OutputPeak, 1e-7)));
        // The measured delay leaves out the plugins' own, which they report,
        // and inline noise suppression's, which the engine reports.
        var (plugins, effects) = PluginPresentation.AddedDelayMs(_state);
        var total = meters.LatencyMs + plugins + effects;
        ShowRoutingMeters(meters, total, plugins, effects);
        ShowStreamMeters(meters, total, plugins, effects);
        WatchAsioDropouts(meters);
    }

    /// <summary>
    /// Makes the window larger by up to this many physical pixels, so a docked
    /// plugin shows in full. It stays on its screen and is left alone when
    /// maximized or snapped full screen.
    /// </summary>
    private void MakeRoom(int width, int height)
    {
        if (_closed || AppWindow.Presenter is not Microsoft.UI.Windowing.OverlappedPresenter { State: Microsoft.UI.Windowing.OverlappedPresenterState.Restored }) { return; }
        var area = Microsoft.UI.Windowing.DisplayArea.GetFromWindowId(AppWindow.Id, Microsoft.UI.Windowing.DisplayAreaFallback.Nearest).WorkArea;
        var bounds = LayoutPolicy.Grow(
            new(AppWindow.Position.X, AppWindow.Position.Y, AppWindow.Size.Width, AppWindow.Size.Height),
            width, height, new(area.X, area.Y, area.Width, area.Height));
        AppWindow.MoveAndResize(new Windows.Graphics.RectInt32(bounds.X, bounds.Y, bounds.Width, bounds.Height));
    }

    private void OnEngineDisconnected(object? sender, EventArgs e) => DispatcherQueue.TryEnqueue(async () =>
    {
        if (_closed || !ReferenceEquals(sender, _engine)) { return; }
        await DisconnectAsync();
        if (_inTray) { _exiting = true; Close(); return; }
        SetAudioControlsEnabled(false);
        SetRoutingEnabled(false);
        SetChainEnabled(false);
        SetTransportEnabled(false);
        ShowVersion();
        if (_state is { } state) { ShowState(state with { Status = AudioStatus.Stopped, Streams = null }, false); }
        ShowRoutingStream();
        ShowError(new IOException("The audio engine stopped. Reconnect to restart it."));
    });

    private async Task DisconnectAsync()
    {
        if (_engine is not { } engine) { return; }
        _engine = null;
        UpdateOverview();
        UpdateSoundChecks();
        _chain.Disconnect();
        _headphoneChain.Disconnect();
        _headphoneView?.ShowState(null, false);
        _channelsView?.ShowState(null);
        _channelsView?.EngineChanged();
        UpdateFooterHeadphones();
        _headphoneView?.SetControlsEnabled(false);
        engine.DevicesChanged -= OnDevicesChanged;
        engine.AudioStateChanged -= OnAudioStateChanged;
        engine.AudioMetersChanged -= OnAudioMetersChanged;
        engine.PluginParametersChanged -= OnPluginParametersChanged;
        engine.PluginEditorChanged -= OnPluginEditorChanged;
        engine.PluginEditorResized -= OnPluginEditorResized;
        engine.Disconnected -= OnEngineDisconnected;
        EffectsEditor.Plugins = null;
        EffectsEditor.ReadAnalysis = null;
        if (_headphoneView is { } view) { view.Editor.ReadAnalysis = null; }
        await engine.DisposeAsync();
    }

    private void ShowPresets(PresetList presets)
    {
        var managed = ManagedPreset.SelectedItem as string;
        _presetNames = presets.Names;
        // A saved preset that was deleted or renamed elsewhere is no longer the one loaded.
        if (_activePreset is { Starter: false } active && !presets.Names.Contains(active.Name)) { ShowActivePreset(null); }
        ManagedPreset.ItemsSource = presets.Names;
        ManagedPreset.SelectedItem = presets.Names.Contains(managed ?? "") ? managed
            : _activePreset is { Starter: false } loaded ? loaded.Name : presets.Names.FirstOrDefault();
    }

    /// <summary>The preset last loaded or saved, shown on the preset button.</summary>
    private void ShowActivePreset(ActivePreset? preset)
    {
        _activePreset = preset;
        UpdateOverview();
        PresetChoiceText.Text = preset?.Name ?? "Preset";
        PresetChoiceText.Foreground = preset is null
            ? (Microsoft.UI.Xaml.Media.Brush)Application.Current.Resources["TextFillColorSecondaryBrush"]
            : (Microsoft.UI.Xaml.Media.Brush)Application.Current.Resources["TextFillColorPrimaryBrush"];
        ToolTipService.SetToolTip(PresetChoice, preset is null ? "Load a preset"
            : preset.Starter ? $"Built-in preset: {preset.Name}. Load another, or save it as your own." : $"Preset: {preset.Name}. Load another.");
        var stored = preset is null ? null : preset.Starter ? BuiltInPresetPrefix + preset.Name : preset.Name;
        if (_preferences.Preset != stored) { _preferences = _preferences with { Preset = stored }; SavePreferences(); }
        QueueSetupGuideRefresh();
    }

    private void OnPresetChoiceOpening(object? sender, object e)
    {
        EffectsEditor.SetOverlayOpen(true);
        // As wide as the button it drops from.
        PresetChoiceMenu.MenuFlyoutPresenterStyle = new Style(typeof(MenuFlyoutPresenter))
        { Setters = { new Setter(FrameworkElement.MinWidthProperty, PresetChoice.ActualWidth) } };
        PresetChoiceMenu.Items.Clear();
        AddPresetItems(PresetChoiceMenu.Items, "PresetChoice");
    }

    private void OnPresetChoiceClosed(object? sender, object e) => EffectsEditor.SetOverlayOpen(false);

    /// <summary>
    /// Your presets first, then the built-in ones in a submenu, then saving and
    /// managing. Shared by the preset button and the app menu.
    /// </summary>
    private void AddPresetItems(IList<MenuFlyoutItemBase> items, string group)
    {
        var connected = _engine is not null && !_busy;
        foreach (var name in _presetNames)
        {
            var presetName = name;
            var item = new RadioMenuFlyoutItem { Text = presetName, GroupName = group, IsChecked = _activePreset is { Starter: false } a && a.Name == presetName, IsEnabled = connected };
            item.Click += async (_, _) => await LoadPresetAsync(presetName);
            items.Add(item);
        }
        if (_presetNames.Count == 0)
        {
            items.Add(new MenuFlyoutItem { Text = "No saved presets yet", IsEnabled = false });
        }
        var builtIn = new MenuFlyoutSubItem { Text = "Built-in", Icon = new FontIcon { Glyph = "\uE734" }, IsEnabled = connected };
        foreach (var starter in StarterPresets.All)
        {
            var choice = starter;
            var item = new RadioMenuFlyoutItem { Text = choice.Name, GroupName = group + "BuiltIn", IsChecked = _activePreset is { Starter: true } a && a.Name == choice.Name };
            ToolTipService.SetToolTip(item, choice.Description);
            item.Click += async (_, _) => await LoadStarterAsync(choice);
            builtIn.Items.Add(item);
        }
        items.Add(new MenuFlyoutSeparator());
        items.Add(builtIn);
        items.Add(new MenuFlyoutSeparator());
        var save = new MenuFlyoutItem { Text = "Save current chain…", Icon = new FontIcon { Glyph = "\uE74E" }, IsEnabled = connected };
        save.Click += (_, _) => OpenPresets(focusName: true);
        items.Add(save);
        var manage = new MenuFlyoutItem { Text = "Manage presets…", Icon = new FontIcon { Glyph = "\uE8F1" } };
        manage.Click += (_, _) => OpenPresets(focusName: false);
        items.Add(manage);
    }

    private void OpenPresets(bool focusName)
    {
        if (PresetOverlay.Visibility != Visibility.Visible) { OnPresetsClicked(this, new RoutedEventArgs()); }
        if (!focusName) { return; }
        if (string.IsNullOrWhiteSpace(PresetName.Text) && _activePreset is { } active) { PresetName.Text = active.Starter ? $"My {active.Name.ToLowerInvariant()}" : active.Name; }
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
        {
            if (PresetOverlay.Visibility == Visibility.Visible) { PresetName.Focus(FocusState.Programmatic); PresetName.SelectAll(); }
        });
    }

    private void OnPresetsClicked(object sender, RoutedEventArgs e)
    {
        if (PresetOverlay.Visibility == Visibility.Visible) { ClosePresets(restoreFocus: true); return; }
        if (SettingsSurface.Visibility == Visibility.Visible) { OnSettingsClicked(this, new RoutedEventArgs()); }
        if (_activePreset is { Starter: false } active) { ManagedPreset.SelectedItem = active.Name; }
        ShowPresetResult(string.Empty);
        PresetOverlay.Visibility = Visibility.Visible;
        RevealPresets();
        MainSurface.IsEnabled = false;
        UpdateMixerView();
        PresetPanel.ChangeView(null, 0, null, disableAnimation: true);
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
        {
            if (PresetOverlay.Visibility == Visibility.Visible) { ClosePresetsButton.Focus(FocusState.Programmatic); }
        });
    }

    private void OnClosePresetsClicked(object sender, RoutedEventArgs e) => ClosePresets(restoreFocus: true);

    private void OnPresetScrimTapped(object sender, Microsoft.UI.Xaml.Input.TappedRoutedEventArgs e) => ClosePresets(restoreFocus: true);

    private void ClosePresets(bool restoreFocus)
    {
        if (PresetOverlay.Visibility != Visibility.Visible) { return; }
        PresetOverlay.Visibility = Visibility.Collapsed;
        MainSurface.IsEnabled = true;
        UpdateMixerView();
        if (restoreFocus) { PresetMenu.Focus(FocusState.Programmatic); }
    }

    private void OnManagedPresetChanged(object sender, SelectionChangedEventArgs e) => UpdatePresetActions();

    private void UpdatePresetActions() =>
        LoadPresetButton.IsEnabled = ExportPresetButton.IsEnabled = SavePresetButton.IsEnabled && ManagedPreset.SelectedItem is string;

    private void ShowPresetResult(string message)
    {
        PresetResult.Text = message;
        PresetResult.Visibility = message.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    private async void OnApplyChainClicked(object sender, RoutedEventArgs e) => await RunCommandAsync(async engine =>
    {
        if (await _chain.ApplyAsync(chain => engine.SetChainAsync(chain, _lifetime.Token), immediately: true) is not { } state) { return; }
        ShowState(state, false);
        ShowChainMessage("Chain applied. Audio devices stayed open.");
    });

    private void OnDiscardChainClicked(object sender, RoutedEventArgs e) => _chain.Discard();

    private async void OnSavePresetClicked(object sender, RoutedEventArgs e) => await RunCommandAsync(async engine =>
    {
        // The engine saves its own chain; an edit still in the debounce goes first.
        if (_chain.IsDirty && await _chain.ApplyAsync(chain => engine.SetChainAsync(chain, _lifetime.Token), immediately: true) is { } applied)
        {
            _state = applied;
        }
        ShowPresets(await engine.SavePresetAsync(PresetName.Text, _lifetime.Token));
        ShowActivePreset(new(PresetName.Text, false));
        ManagedPreset.SelectedItem = PresetName.Text;
        ShowPresetResult($"Saved {PresetName.Text}.");
    });

    private async void OnLoadPresetClicked(object sender, RoutedEventArgs e) =>
        await LoadPresetAsync(ManagedPreset.SelectedItem as string);

    private async Task LoadPresetAsync(string? name) => await RunCommandAsync(async engine =>
    {
        if (name is null) { return; }
        if (await _chain.ReplaceAsync(() => engine.LoadPresetAsync(name, _lifetime.Token)) is not { } state) { return; }
        ShowState(state, false);
        ShowActivePreset(new(name, false));
        ManagedPreset.SelectedItem = name;
        if (PresetOverlay.Visibility == Visibility.Visible) { ShowPresetResult($"Loaded {name}."); }
        else { ShowChainMessage($"Loaded {name}. Device, monitor volume and mute settings were preserved."); }
    });

    /// <summary>A built-in chain replaces the current one; nothing is written to the preset folder.</summary>
    private async Task LoadStarterAsync(StarterPresets.Starter starter) => await RunCommandAsync(async engine =>
    {
        if (await _chain.ReplaceAsync(() => engine.SetChainAsync(starter.Chain, _lifetime.Token)) is not { } state) { return; }
        ShowState(state, false);
        ShowActivePreset(new(starter.Name, true));
        if (EffectsEditor.View is ChainView.Split or ChainView.Editor) { EffectsEditor.ShowOverview(); }
        ShowChainMessage($"Loaded the built-in {starter.Name} preset. Save it to keep your own changes as a preset.");
    });

    private async void OnExportPresetClicked(object sender, RoutedEventArgs e) => await RunCommandAsync(async engine =>
    {
        if (ManagedPreset.SelectedItem is not string name) { return; }
        PresetJson.Text = (await engine.ExportPresetAsync(name, _lifetime.Token)).Json;
        ShowPresetResult($"Exported {name} as JSON.");
    });

    private async void OnImportPresetClicked(object sender, RoutedEventArgs e) => await RunCommandAsync(async engine =>
    {
        ShowPresets(await engine.ImportPresetAsync(PresetJson.Text, _lifetime.Token));
        ShowPresetResult("Preset imported. Select it to load it.");
    });

    private async void OnRoutingChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_fillingDevices || _showingState || _engine is null || _busy) { return; }
        await RunCommandAsync(async engine => ShowState(await engine.ConfigureAudioAsync(Configuration(), _lifetime.Token), true));
    }

    private async void OnMuteClicked(object sender, RoutedEventArgs e)
    {
        await ApplyMuteAsync();
    }

    private async void OnMonitorClicked(object sender, RoutedEventArgs e) => await ApplyMonitorAsync();

    /// <summary>Sends the monitor button's state with the engine's other settings unchanged.</summary>
    private async Task ApplyMonitorAsync()
    {
        await RunCommandAsync(async engine =>
        {
            if (_state is not {} current) { return; }
            var state = current.Settings;
            ShowState(await engine.ConfigureAudioAsync(new(state.CaptureDeviceId,state.RenderDeviceId,state.CaptureChannel,
                state.GainDb,state.Muted,state.LowLatency,MonitorButton.IsChecked == true,MonitorDevice.SelectedValue as string),_lifetime.Token),true);
        });
    }

    private void OnSettingsClicked(object sender, RoutedEventArgs e)
    {
        ClosePresets(restoreFocus: false);
        var settings = SettingsSurface.Visibility != Visibility.Visible;
        if (!settings) { _ = SettingsSoundCheck.CancelAsync(); }
        SettingsSurface.Visibility = settings ? Visibility.Visible : Visibility.Collapsed;
        SectionTabs.Visibility = settings ? Visibility.Collapsed : Visibility.Visible;
        MixerSurface.Visibility = settings ? Visibility.Collapsed : Visibility.Visible;
        // The back arrow shows beside the yap menu while Settings is open. Hiding
        // it while it has focus would drop keyboard focus (and confuse screen
        // readers), so focus moves to the yap menu first.
        if (!settings && SettingsButton.FocusState != FocusState.Unfocused) { LogoMenuButton.Focus(SettingsButton.FocusState); }
        SettingsButton.Visibility = settings ? Visibility.Visible : Visibility.Collapsed;
        QueueTitleBarRegions();
        UpdateMixerView();
        Reveal(settings ? SettingsSurface : MixerSurface);
    }

    private void OnSettingsTabChanged(SelectorBar sender, SelectorBarSelectionChangedEventArgs e)
    {
        var selected = sender.SelectedItem;
        SettingsScroll.Visibility = selected == AppearanceTab ? Visibility.Visible : Visibility.Collapsed;
        if (selected != AudioTab) { _ = SettingsSoundCheck.CancelAsync(); }
        AudioScroll.Visibility = selected == AudioTab ? Visibility.Visible : Visibility.Collapsed;
        HotkeysScroll.Visibility = selected == HotkeysTab ? Visibility.Visible : Visibility.Collapsed;
        PluginsScroll.Visibility = selected == PluginsTab ? Visibility.Visible : Visibility.Collapsed;
        AboutScroll.Visibility = selected == AboutButton ? Visibility.Visible : Visibility.Collapsed;
        if (selected == PluginsTab) { _ = RefreshPluginCompatibilityAsync(); }
        if (_preferencesReady) { AdaptLayout(); }
        RevealSettingsSection(selected);
    }

    private void OnAppearanceChanged(object sender, SelectionChangedEventArgs e)
    {
        if (!_preferencesReady) { return; }
        _preferences = _preferences with
        {
            Theme = ThemeChoice.SelectedItem as string ?? "Dark",
            Background = BackgroundChoice.SelectedItem as string ?? "Solid",
            Scale = ScaleChoice.SelectedIndex switch { 1 => 125, 2 => 150, _ => 0 },
            Editor = EditorChoice.SelectedItem as string ?? "Inline"
        };
        ApplyAppearance(); SavePreferences();
    }

    private static readonly Dictionary<string,string> TintPresets = new()
    {
        ["Chartreuse"]="#A6FF00", ["Graphite"]="#59636B", ["Ice"]="#5AA9E6",
        ["Violet"]="#A78BFA", ["Rose"]="#F28BA8"
    };

    private void UpdateTintControls()
    {
        _updatingTintControls = true;
        try
        {
            TintHex.Text = _preferences.Tint;
            TintPresetChoice.SelectedItem = TintPresets.FirstOrDefault(p=>p.Value==_preferences.Tint).Key ?? "Custom";
            TintCustomRow.Visibility = TintPresetChoice.SelectedItem as string == "Custom" ? Visibility.Visible : Visibility.Collapsed;
        }
        finally { _updatingTintControls=false; }
    }

    private void OnTintPresetChanged(object sender, SelectionChangedEventArgs e)
    {
        if (!_preferencesReady || _updatingTintControls) { return; }
        if (TintPresetChoice.SelectedItem is string choice && TintPresets.TryGetValue(choice,out var color))
        {
            _preferences = _preferences with { Tint=color };
            UpdateTintControls(); ApplyAppearance(); SavePreferences();
        }
        else { TintCustomRow.Visibility = Visibility.Visible; TintHex.Focus(FocusState.Programmatic); }
    }

    private void OnTintHexChanged(object sender, TextChangedEventArgs e)
    {
        if (ApplyTintButton is null || TintError is null) { return; }
        var valid = UiPreferences.TryNormalizeTint(TintHex.Text,out _);
        ApplyTintButton.IsEnabled = valid;
        TintError.Visibility = valid ? Visibility.Collapsed : Visibility.Visible;
    }

    private void OnApplyTintClicked(object sender, RoutedEventArgs e)
    {
        if (!UiPreferences.TryNormalizeTint(TintHex.Text,out var color)) { return; }
        _preferences = _preferences with { Tint=color };
        UpdateTintControls(); ApplyAppearance(); SavePreferences();
    }

    private void OnTintStrengthChanged(object sender, Microsoft.UI.Xaml.Controls.Primitives.RangeBaseValueChangedEventArgs e)
    {
        if (!_preferencesReady) { return; }
        _preferences = _preferences with { TintStrength=(int)Math.Round(e.NewValue) };
        ApplyAppearance(); _tintSaveTimer.Stop(); _tintSaveTimer.Start();
    }

    private void SavePreferences()
    {
        try { _preferences.Save(); }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException) { ShowSettingsResult($"Could not save preferences: {e.Message}"); }
    }

    private bool HighContrast
    {
        get { try { return _accessibility.HighContrast; } catch (System.Runtime.InteropServices.COMException) { return false; } }
    }

    private void ApplyAppearance()
    {
        Root.RequestedTheme = _preferences.Theme switch { "Light" => ElementTheme.Light, "System" => ElementTheme.Default, _ => ElementTheme.Dark };
        var light = _preferences.Theme == "Light" || (_preferences.Theme == "System" && new Windows.UI.ViewManagement.UISettings().GetColorValue(Windows.UI.ViewManagement.UIColorType.Background).R > 128);
        // The caption buttons otherwise follow Windows' theme, not yap's.
        var highContrast = HighContrast;
        AppWindow.TitleBar.PreferredTheme = highContrast ? Microsoft.UI.Windowing.TitleBarTheme.UseDefaultAppMode
            : light ? Microsoft.UI.Windowing.TitleBarTheme.Light : Microsoft.UI.Windowing.TitleBarTheme.Dark;
        var contrastBackground = highContrast ? _systemUi.GetColorValue(Windows.UI.ViewManagement.UIColorType.Background) : default;
        BackdropStatus.Text = _appearance.Apply(Host,_preferences,light,highContrast,contrastBackground);
        BackdropStatus.Visibility = BackdropStatus.Text.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
        TintPresetChoice.IsEnabled = TintHex.IsEnabled = TintStrength.IsEnabled = _preferences.Background != "Solid" && !highContrast;
        ApplyTintButton.IsEnabled = TintHex.IsEnabled && UiPreferences.TryNormalizeTint(TintHex.Text,out _);
        TintStrengthText.Text = $"{_preferences.TintStrength}%";
        Footer.Background = new SolidColorBrush(highContrast ? contrastBackground : WindowAppearance.FooterLayer(light));
        PresetScrim.Background = WindowAppearance.ScrimBrush(light, highContrast, contrastBackground);
        PresetDialogCard.Background = new SolidColorBrush(highContrast ? contrastBackground : WindowAppearance.DialogColor(_preferences, light));
        _palette.CardBackground = PresetDialogCard.Background;
        _palette.ScrimBackground = PresetScrim.Background;
        _guide.CardBackground = PresetDialogCard.Background;
        _guide.ScrimBackground = PresetScrim.Background;
        var accent = highContrast ? _systemUi.GetColorValue(Windows.UI.ViewManagement.UIColorType.Foreground) : Windows.UI.Color.FromArgb(255,166,255,0);
        var onAccent = highContrast ? contrastBackground : Microsoft.UI.Colors.Black;
        foreach (var key in new[] {"CheckBoxCheckBackgroundFillChecked","CheckBoxCheckBackgroundFillCheckedPointerOver","CheckBoxCheckBackgroundStrokeChecked","ToggleButtonBackgroundChecked","ToggleButtonBackgroundCheckedPointerOver","ProgressBarForeground"})
        { Application.Current.Resources[key] = new SolidColorBrush(accent); }
        foreach (var key in new[] {"CheckBoxCheckGlyphForegroundChecked","ToggleButtonForegroundChecked"})
        { Application.Current.Resources[key] = new SolidColorBrush(onAccent); }
        var sliderAccent=highContrast?accent:light?Windows.UI.Color.FromArgb(255,63,99,0):accent;
        foreach(var key in new[]{"SliderThumbBackground","SliderThumbBackgroundPointerOver","SliderThumbBackgroundPressed","SliderTrackValueFill","SliderTrackValueFillPointerOver","SliderTrackValueFillPressed"})
        {Application.Current.Resources[key]=new SolidColorBrush(sliderAccent);}
        void StyleEditor(ChainEditor editor)
        {
            editor.ApplyPresentation(light ? ElementTheme.Light : ElementTheme.Dark, _preferences.Scale == 0 ? 1 : _preferences.Scale / 100.0, _preferences, highContrast, contrastBackground);
            editor.PreferPopOut = _preferences.Editor == "Pop out";
        }
        StyleEditor(EffectsEditor);
        if (_headphoneView is { } headphones) { StyleEditor(headphones.Editor); }
        foreach (var editor in _channelsView?.Editors ?? []) { StyleEditor(editor); }
        if (_engine is { } engine) { WindowAppearance.ApplyPluginCaptions(engine.Info.Pid, _preferences, light, highContrast); }
        AdaptLayout();
    }

    /// <summary>The layout choices that change only at breakpoints, not with every pixel of a resize.</summary>
    private readonly record struct LayoutMode(bool Tabs, bool WrapFooter, bool SplitBottom, bool ShowMetadata, bool ShowCounters,
        bool CompactTransport, bool CompactPlugins, bool StackPresetActions, bool SideBySideMeters, bool Short);
    private LayoutMode? _layoutMode;
    /// <summary>The Settings tabs' own padding, kept so narrow windows can tighten it and wide ones restore it.</summary>
    private Thickness? _settingsTabPadding;
    private double _creatorFontSize = -1;

    /// <summary>
    /// Fits the window's content to its size. Runs on every step of a live
    /// resize, so the per-step part only sets sizes; controls move between
    /// panels and grid cells only when a breakpoint is crossed. Re-parenting or
    /// re-templating on every step is what made resizing flicker and stutter.
    /// </summary>
    private void AdaptLayout()
    {
        if (Root.XamlRoot is not { } xr) { return; }
        using var timing = ResizeProbe.Time("MainWindow.AdaptLayout");
        var policy = LayoutPolicy.FromViewport(xr.Size.Width, xr.Size.Height, _preferences.Scale);
        var scale = policy.Scale;
        var width = xr.Size.Width / scale;
        // The host lays Root out at the window's size divided by the scale, in
        // the same layout pass as the window's own size change.
        Host.ContentScale = scale;
        const double gutter = 16;

        // Reserve the caption buttons' width (reported in physical pixels).
        var caption = new GridLength(Math.Max(0, AppWindow.TitleBar.RightInset / xr.RasterizationScale / scale));
        if (!CaptionSpace.Width.Equals(caption)) { CaptionSpace.Width = caption; }
        // The Routing view's cards: the window's width on a phone-sized window, at most 560 px.
        ArrangeCompactCaptions(width);
        ArrangeNavigation(width);
        var workspaceWidth = width - 2 * gutter;
        var routingWidth = Math.Clamp(workspaceWidth, 0, 560);
        if (RoutingViewCard.Width != routingWidth) { RoutingViewCard.Width = routingWidth; }

        // The footer's stream status needs room beside the input and output pickers.
        var mode = new LayoutMode(policy.Tabs, policy.WrapFooter, policy.Tabs && width < 350, policy.ShowMetadata && width >= 1240, policy.ShowCounters,
            policy.CompactTransport, width < 520, width < 320, policy.Tabs && width >= 460, policy.Height < 560);
        if (mode != _layoutMode)
        {
            _layoutMode = mode;
            ApplyLayoutMode(mode);
        }

        EffectsEditor.LogicalWidth = Math.Max(200, workspaceWidth);
        if (_headphoneView is { } headphones) { headphones.Editor.LogicalWidth = EffectsEditor.LogicalWidth; }
        _channelsView?.SetEditorWidth(EffectsEditor.LogicalWidth);
        if (!mode.Tabs) { FitFooterDevices(width, mode.ShowMetadata); }

        AdaptAbout(width);
    }

    private double _deviceWidth = -1;
    /// <summary>The footer pills' content widths: the least they keep, and the most they take before the meters get the rest.</summary>
    private const double PillMinWidth = 96, PillFloorWidth = 64, MicPillMaxWidth = 200, VirtualMicPillMaxWidth = 200, OutputPillMaxWidth = 180;
    private const double HeadphoneFullWidth = 188, HeadphoneCompactWidth = 156;

    /// <summary>
    /// Sizes the footer's pills (microphone, virtual mic, output) to what the
    /// row leaves after the user's other footer parts and the meters' share
    /// (a fifth of the window, 140 to 260 px):
    /// each keeps 96 px, the rest is shared out up to their full widths, and
    /// what is left after that goes to the meters. Short of even that, the
    /// pills give way together down to 64 px, and their text trims.
    /// </summary>
    private void FitFooterDevices(double width, bool roomy)
    {
        // Transport: two 36 px toggles and the monitor with its chevron (56), 8 px apart.
        // Pills and headphone EQ: their content and 20 px of padding. Parts sit 16 px apart.
        var visible = FooterLayout.Visible(_preferences.FooterOrder, _preferences.FooterHidden, tabs: false, _footerHeadphones);
        const double padding = 32, gap = 16, pillPadding = 20;
        var transport = visible.Contains(FooterLayout.Transport) ? 144 : 0;
        var headphoneWidth = visible.Contains(FooterLayout.Headphones) ? (roomy ? HeadphoneFullWidth : HeadphoneCompactWidth) + pillPadding : 0;
        var meters = visible.Contains(FooterLayout.Meters) ? Math.Clamp(width * 0.2, 140, 260) : 0;
        // Without meters, a spacer column takes the room: one more gap.
        var gaps = (visible.Count - (meters > 0 ? 1 : 0)) * gap;
        var pills = new List<(Grid Content, double Max)>();
        if (visible.Contains(FooterLayout.Input)) { pills.Add((MicPill, MicPillMaxWidth)); }
        if (visible.Contains(FooterLayout.VirtualMic)) { pills.Add((VirtualMicPill, VirtualMicPillMaxWidth)); }
        if (visible.Contains(FooterLayout.Status)) { pills.Add((Details, OutputPillMaxWidth)); }
        var room = width - padding - transport - headphoneWidth - gaps - meters - pills.Count * pillPadding;
        var widths = FooterPillWidths(room, pills.Select(p => p.Max).ToList());
        var key = widths.Sum() + widths.Count * 1000;
        if (key == _deviceWidth) { return; }
        _deviceWidth = key;
        for (var i = 0; i < pills.Count; i++) { pills[i].Content.Width = widths[i]; }
    }

    /// <summary>
    /// Shares <paramref name="room"/> between pills: each its minimum, then
    /// equal shares of the rest up to each one's maximum, or, short of the
    /// minimums, equal widths no smaller than the floor.
    /// </summary>
    private static List<double> FooterPillWidths(double room, IReadOnlyList<double> max)
    {
        if (max.Count == 0) { return []; }
        var widths = max.Select(_ => PillMinWidth).ToList();
        var spare = room - PillMinWidth * max.Count;
        if (spare < 0)
        {
            var each = Math.Max(PillFloorWidth, Math.Floor(room / max.Count));
            return max.Select(_ => each).ToList();
        }
        // Equal shares; a pill that reaches its maximum hands the rest on.
        for (var open = max.Count; open > 0 && spare >= 1;)
        {
            var share = spare / open;
            open = 0;
            for (var i = 0; i < widths.Count; i++)
            {
                var add = Math.Min(share, max[i] - widths[i]);
                if (add <= 0) { continue; }
                widths[i] += add;
                spare -= add;
                if (widths[i] < max[i]) { open++; }
            }
        }
        return widths.Select(w => Math.Round(w)).ToList();
    }

    private void AdaptAbout(double width)
    {
        if (AboutScroll.Visibility != Visibility.Visible) { return; }
        var aboutHeight = Math.Max(320, AboutScroll.ActualHeight);
        if (AboutBody.MinHeight != aboutHeight) { AboutBody.MinHeight = aboutHeight; }
        var fontSize = Math.Round(Math.Clamp(width / 16, 32, 56));
        if (fontSize != _creatorFontSize) { _creatorFontSize = fontSize; CreatorName.FontSize = fontSize; }
    }

    /// <summary>
    /// Narrow windows keep presets in the footer. While the effect browser is
    /// open that row steps aside, so the effect list keeps its room.
    /// </summary>
    private void UpdateFooterPresets() => FooterPresets.Visibility =
        SettingsSurface.Visibility != Visibility.Visible && MixerTabs.Visibility == Visibility.Visible && _page == MixerPage.Effects && !EffectsEditor.IsBrowserOpen
        && !(_layoutMode is { Short: true, SplitBottom: true } && EffectsTab.IsChecked == true && CableHint.IsOpen)
        && !FooterLayout.Hidden(_preferences.FooterHidden).Contains(FooterLayout.Presets) ? Visibility.Visible : Visibility.Collapsed;

    private void ApplyLayoutMode(LayoutMode mode)
    {
        // Wide windows: input and output in the footer, presets at the top of
        // the effects sidebar. Tabbed (narrow) windows move input and output to
        // the Routing view and presets to the footer.
        var tabs = mode.Tabs;
        var compact = tabs && mode.Short;
        MixerSurface.Padding = new(16, 0, 16, compact ? 4 : 16);
        MixerTabs.Margin = new(0, 0, 0, compact ? 4 : 12);
        Notices.Margin = new(0, 0, 0, compact ? 4 : 12);
        // The input stacks over the output in the Routing view; wide windows
        // choose both from the footer's microphone and output pills instead.
        Place(PresetHeader, tabs ? FooterPresets : EffectsEditor.SidebarPresets, 0);
        UpdateMixerTabs();
        UpdateFooterPresets();
        _deviceWidth = -1;
        UpdateMixerView();
        QueueTitleBarRegions();

        // Footer. Wide windows: one row of meters, input, output, stream
        // status and transport icons. Tabbed windows: slim meters, side by side
        // when they fit, then presets and transport; the stream details are in
        // the Routing view's Stream card there. The user's order and hidden
        // parts apply to both (ApplyFooterLayout).
        ApplyFooterLayout();
        Footer.Padding = tabs ? new Thickness(12, 8, 12, 8) : new Thickness(16, 10, 16, 10);
        Footer.ColumnSpacing = tabs ? 8 : 16;
        Footer.RowSpacing = tabs ? 8 : 0;
        _input.Compact = _output.Compact = true;
        // Side by side: input in the first column, output in the second.
        var sideBySide = mode.SideBySideMeters;
        MeterPanel.ColumnDefinitions[1].Width = sideBySide ? new GridLength(1, GridUnitType.Star) : new GridLength(0);
        MeterPanel.ColumnSpacing = sideBySide ? 16 : 0;
        Grid.SetRow(OutputMeterHost, sideBySide ? 0 : 1);
        Grid.SetColumn(OutputMeterHost, sideBySide ? 1 : 0);
        // Wide windows: the virtual mic has its own footer pill. Tabbed windows: the pill in the Routing view.
        CableSwitch.Visibility = tabs ? Visibility.Visible : Visibility.Collapsed;
        // (FitFooterDevices sizes the footer's pills to the row.)
        // Narrow windows: headphone EQ takes the presets' row, as wide as the row leaves.
        if (tabs) { HeadphoneDetails.ClearValue(FrameworkElement.WidthProperty); }
        else { HeadphoneDetails.Width = mode.ShowMetadata ? HeadphoneFullWidth : HeadphoneCompactWidth; }
        HeadphoneStatusButton.HorizontalAlignment = tabs ? HorizontalAlignment.Stretch : HorizontalAlignment.Left;
        MonitorMenuButton.Visibility = tabs ? Visibility.Collapsed : Visibility.Visible;
        Grid.SetRow(PluginScanActions, mode.CompactPlugins ? 1 : 0);
        Grid.SetColumn(PluginScanActions, mode.CompactPlugins ? 0 : 1);
        Grid.SetColumnSpan(PluginScanActions, mode.CompactPlugins ? 2 : 1);
        PresetActions.Orientation = mode.StackPresetActions ? Orientation.Vertical : Orientation.Horizontal;
        // Centred section bar, unless it needs the whole row.
        SettingsTabs.HorizontalAlignment = mode.CompactPlugins ? HorizontalAlignment.Stretch : HorizontalAlignment.Center;
        // Stack short device pickers under the description without clipping
        // the dropdown arrow at the largest interface size.
        MonitorDevice.MinWidth = AsioDriverChoice.MinWidth = AsioBufferChoice.MinWidth = mode.StackPresetActions ? 120 : 240;
        MonitorTapChoiceBox.MinWidth = InputChannelsChoice.MinWidth = mode.StackPresetActions ? 120 : 200;
        // Narrow windows use less horizontal padding between Settings tabs.
        SettingsTabs.Margin = mode.CompactPlugins ? new Thickness(4, 0, 4, 4) : new Thickness(16, 0, 16, 4);
        var padding = _settingsTabPadding ??= AppearanceTab.Padding;
        foreach (var tab in SettingsTabs.Items) { tab.Padding = mode.CompactPlugins ? padding with { Left = 6, Right = 6 } : padding; }
    }

    /// <summary>Controls that can sit in the title bar; everything else there drags the window.</summary>
    private FrameworkElement[] TitleBarControls => [SettingsButton, LogoMenuButton, SearchCommands, SectionTabs, UpdateButton];
    private bool _titleBarRegionsQueued;

    private void QueueTitleBarRegions()
    {
        if (_titleBarRegionsQueued) { return; }
        _titleBarRegionsQueued = true;
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () => { _titleBarRegionsQueued = false; UpdateTitleBarRegions(); });
    }

    /// <summary>
    /// The title bar drags the window except where its controls are: those
    /// rectangles pass clicks through to the controls. Recomputed whenever the
    /// toolbar or a control in it changes size or moves between layouts.
    /// </summary>
    private void UpdateTitleBarRegions()
    {
        if (_closed || AppTitleBar.XamlRoot is not { } xr) { return; }
        var rasterization = xr.RasterizationScale;
        var rects = new List<RectInt32>();
        // While the setup guide covers the window, its title bar only drags it.
        foreach (var control in _guide.IsOpen ? Array.Empty<FrameworkElement>() : TitleBarControls)
        {
            if (control.ActualWidth <= 0 || control.Visibility != Visibility.Visible || !IsInside(control, AppTitleBar)) { continue; }
            var bounds = control.TransformToVisual(null).TransformBounds(new Windows.Foundation.Rect(0, 0, control.ActualWidth, control.ActualHeight));
            rects.Add(new RectInt32((int)Math.Floor(bounds.X * rasterization), (int)Math.Floor(bounds.Y * rasterization),
                (int)Math.Ceiling(bounds.Width * rasterization), (int)Math.Ceiling(bounds.Height * rasterization)));
        }
        Microsoft.UI.Input.InputNonClientPointerSource.GetForWindowId(AppWindow.Id)
            .SetRegionRects(Microsoft.UI.Input.NonClientRegionKind.Passthrough, rects.ToArray());
    }

    private static bool IsInside(DependencyObject element, DependencyObject ancestor)
    {
        for (var current = element; current is not null; current = VisualTreeHelper.GetParent(current))
        {
            if (current == ancestor) { return true; }
        }
        return false;
    }

    /// <summary>
    /// Moves a routing or preset control to another of its panels, at the given
    /// position. Membership is checked in each panel's children: an element in
    /// a panel that has never been loaded reports no Parent.
    /// </summary>
    private void Place(FrameworkElement element, Panel target, int index)
    {
        if (target.Children.Contains(element)) { return; }
        foreach (var panel in new Panel[] { RoutingPageBody, EffectsEditor.SidebarPresets, FooterPresets, RoutingGrid })
        {
            if (panel != target) { panel.Children.Remove(element); }
        }
        target.Children.Insert(Math.Min(index, target.Children.Count), element);
    }

    /// <summary>Which mixer view shows: both side by side, or the one chosen in the segmented control.</summary>
    private void UpdateMixerView()
    {
        var channelsList = _page == MixerPage.Channels && _channelsView?.ShownEditor is null;
        var tabs = _layoutMode?.Tabs == true && HasLocalTabs;
        UpdateMixerTabs();
        var routing = tabs && _page == MixerPage.Effects && RoutingTab.IsChecked == true;
        RoutingPage.Visibility = routing ? Visibility.Visible : Visibility.Collapsed;
        var page = routing ? MixerPage.Effects : _page;
        SoundboardHost.Visibility = page == MixerPage.Soundboard ? Visibility.Visible : Visibility.Collapsed;
        var headphones = page == MixerPage.Headphones;
        HeadphoneHost.Visibility = headphones ? Visibility.Visible : Visibility.Collapsed;
        // The footer stays on every page: whether audio runs, its levels and
        // the virtual mic matter while the headphone chain is edited too.
        RoutingTab.Visibility = _page != MixerPage.Effects ? Visibility.Collapsed : Visibility.Visible;
        RoutingTabColumn.Width = _page != MixerPage.Effects ? new GridLength(0) : new GridLength(1, GridUnitType.Star);
        UpdateFooterPresets();
        UpdateNotices();
        ChannelsHost.Visibility = page == MixerPage.Channels ? Visibility.Visible : Visibility.Collapsed;
        if (_channelsView is { } channels) { channels.Active = !_inTray && channelsList && SettingsSurface.Visibility != Visibility.Visible; }
        var effects = page == MixerPage.Effects;
        // The chain area stays visible and hides its own parts: collapsing the whole
        // control drops its list from UI Automation (and screen readers) after later layout changes.
        var view = !tabs ? ChainView.Split : EditorTab.IsChecked == true ? ChainView.Editor : ChainView.List;
        var active = !_inTray && SettingsSurface.Visibility != Visibility.Visible && PresetOverlay.Visibility != Visibility.Visible && !routing;
        EffectsEditor.View = routing || !effects ? ChainView.Hidden : view;
        EffectsEditor.IsSurfaceActive = active && effects;
        if (!active || !effects || view == ChainView.List) { _ = _micPreview.CancelAsync(); }
        if (_headphoneView is { } phones)
        {
            phones.Editor.View = headphones ? view : ChainView.Hidden;
            phones.Editor.IsSurfaceActive = active && headphones;
        }
        _channelsView?.SetEditorView(page == MixerPage.Channels ? view : ChainView.Hidden, active && page == MixerPage.Channels);
    }

    private void OnMixerTabChanged(object sender, RoutedEventArgs e)
    {
        if (!_preferencesReady || _switching) { return; }
        var wasRouting = RoutingPage.Visibility == Visibility.Visible;
        UpdateMixerView();
        RevealMixerTab(wasRouting);
    }

    /// <summary>In the narrow layout, shows one mixer view.</summary>
    private void ShowMixerTab(RadioButton tab)
    {
        if (MixerTabs.Visibility == Visibility.Visible && tab.IsChecked != true) { tab.IsChecked = true; }
    }

    private void OnSavePluginPathsClicked(object sender, RoutedEventArgs e)
    {
        _preferences = _preferences with { PluginPaths = PluginPaths.Text };
        SavePreferences(); ShowSettingsResult("Plugin folders saved. Scan to look in them.");
    }

    private async void OnInspectPluginsClicked(object sender, RoutedEventArgs e) => await ScanPluginsAsync(everything: false);

    private async void OnRescanAllPluginsClicked(object sender, RoutedEventArgs e) => await ScanPluginsAsync(everything: true);

    private IEnumerable<string> PluginRoots()
    {
        var programs = Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles);
        return new[]
        {
            Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Programs", "Common", "VST3"),
            Path.Combine(programs, "Common Files", "VST3"),
            // The usual VST2 folders: there is no single standard one.
            Path.Combine(programs, "VSTPlugins"),
            Path.Combine(programs, "Steinberg", "VSTPlugins"),
            Path.Combine(programs, "Common Files", "VST2"),
            Path.Combine(programs, "Common Files", "Steinberg", "VST2"),
        }.Concat(_preferences.PluginPaths.Split('\n', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries));
    }

    /// <summary>
    /// Finds the VST3 and VST2 files and opens the new and changed ones in the engine's
    /// inspector, a few at a time, each in its own process. Unchanged files reuse
    /// what the last scan found, unless <paramref name="everything"/> is set.
    /// </summary>
    private async Task ScanPluginsAsync(bool everything)
    {
        if (_scanning) { return; }
        _scanning = true;
        ScanPluginsButton.IsEnabled = RescanAllPluginsButton.IsEnabled = false;
        ScanProgress.IsActive = true;
        ScanProgress.Visibility = Visibility.Visible;
        try
        {
            PluginStatus.Text = "Looking for plugin files…";
            var token = _lifetime.Token;
            var problems = new List<string>();
            var roots = PluginRoots().ToList();
            var files = await Task.Run(() => FindPluginBundles(roots, problems, token)
                .Select(bundle => (Bundle: bundle, Stamp: PluginScanCache.Stamp(bundle))).ToArray(), token);
            var cache = PluginScanCache.Index(PluginScanCache.Load());
            var results = new PluginScanCache.Item?[files.Length];
            var leftovers = new List<string>();
            var toOpen = new List<int>();
            for (var i = 0; i < files.Length; i++)
            {
                if (files[i].Stamp is not { } stamp) { leftovers.Add(files[i].Bundle); continue; }
                if (!everything && PluginScanCache.Reusable(cache, files[i].Bundle, stamp) is { } saved) { results[i] = saved; }
                else { toOpen.Add(i); }
            }
            var opened = 0;
            // A few inspectors at once: shells such as Waves take seconds each, but a
            // scan should not starve the audio engine of CPU.
            using var gate = new SemaphoreSlim(Math.Clamp(Environment.ProcessorCount / 4, 1, 4));
            PluginStatus.Text = toOpen.Count == 0 ? "No new or changed plugin files." : $"Opening {toOpen.Count} new or changed plugin files…";
            await Task.WhenAll(toOpen.Select(async i =>
            {
                await gate.WaitAsync(token);
                try { results[i] = await InspectPluginFileAsync(files[i].Bundle, files[i].Stamp!, token); }
                finally { gate.Release(); }
                opened++;
                PluginStatus.Text = $"Opened {opened} of {toOpen.Count}: {Path.GetFileName(files[i].Bundle)}";
            }));
            token.ThrowIfCancellationRequested();

            var items = results.OfType<PluginScanCache.Item>().ToList();
            var catalog = items.SelectMany(item => item.Effects).ToList();
            problems.AddRange(items.Where(item => item.Problem is not null).Select(item => $"{Path.GetFileName(item.Bundle)} — {item.Problem}"));
            var before = PluginCatalog.Load();
            PluginScanCache.Save(items);
            PluginCatalog.Save(catalog);
            PluginShelf.Update(state => state.WithScan(before.Select(PluginLibrary.GroupKey), catalog.Select(PluginLibrary.GroupKey)));
            ShowPluginCatalog(catalog);
            _library.SetProblems(problems, leftovers);
            _library.SetPendingFiles(0);
            EffectsEditor.SetPendingPluginFiles(0);
            File.WriteAllLines(ScanProblemsFile, problems);
            File.WriteAllLines(ScanLeftoversFile, leftovers);
            // The library below counts the plugins; this line says what the scan did.
            var fileCount = files.Length - leftovers.Count;
            var newCount = PluginShelf.State.New.Count;
            PluginStatus.Text = (toOpen.Count == 0 ? $"Scanned {fileCount} files. Nothing changed."
                    : toOpen.Count < fileCount ? $"Scanned {fileCount} files. Opened {toOpen.Count} new or changed; the rest were unchanged."
                    : $"Scanned {fileCount} files.")
                + (newCount > 0 ? $" {newCount} new {(newCount == 1 ? "plugin" : "plugins")}." : string.Empty);
        }
        catch (OperationCanceledException) when (_lifetime.IsCancellationRequested) { }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or System.ComponentModel.Win32Exception)
        { PluginStatus.Text = $"Scan failed: {error.Message}"; }
        finally
        {
            _scanning = false;
            ScanPluginsButton.IsEnabled = RescanAllPluginsButton.IsEnabled = true;
            ScanProgress.IsActive = false;
            ScanProgress.Visibility = Visibility.Collapsed;
        }
    }

    /// <summary>Opens one plugin file in a separate inspector process; a crash or hang there costs only that file.</summary>
    private static async Task<PluginScanCache.Item> InspectPluginFileAsync(string bundle, string stamp, CancellationToken token)
    {
        PluginScanCache.Item Failed(string problem) => new(bundle, stamp, [], problem);
        var start = new System.Diagnostics.ProcessStartInfo(Path.Combine(AppContext.BaseDirectory, EngineLauncher.EngineFileName))
        { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true };
        start.ArgumentList.Add("--inspect-vst3"); start.ArgumentList.Add(bundle);
        using var process = System.Diagnostics.Process.Start(start) ?? throw new IOException("Plugin inspector could not start.");
        var stdout = process.StandardOutput.ReadToEndAsync(token);
        var stderr = process.StandardError.ReadToEndAsync(token);
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
        // Shell plugins (Waves) enumerate hundreds of classes; give them time.
        deadline.CancelAfter(TimeSpan.FromSeconds(30));
        try
        {
            await process.WaitForExitAsync(deadline.Token);
            var json = await stdout; var error = await stderr;
            if (process.ExitCode != 0)
            {
                return Failed(PluginScanProblem.Describe(process.ExitCode, error));
            }
            using var document = System.Text.Json.JsonDocument.Parse(json);
            return new(bundle, stamp, PluginCatalog.Effects(bundle, document.RootElement).ToArray(), null);
        }
        catch (OperationCanceledException)
        {
            if (!process.HasExited) { process.Kill(entireProcessTree: true); }
            token.ThrowIfCancellationRequested();
            return Failed("took longer than 30 seconds to open and was skipped. Scan again to retry it.");
        }
        catch (Exception error) when (error is System.Text.Json.JsonException or KeyNotFoundException or InvalidOperationException)
        {
            return Failed($"the inspector's answer could not be read: {error.Message}");
        }
    }

    private void ShowPluginCatalog(IReadOnlyList<PluginCatalogEntry> catalog)
    {
        EffectsEditor.AvailablePlugins = catalog;
        _library.SetEntries(catalog);
        // Until a scan runs this session, say when to scan rather than repeat the count the library shows.
        if (!_scanning) { PluginStatus.Text = catalog.Count == 0 ? "Scan for installed VST3 and VST2 effects." : "Scan again after installing or updating plugins."; }
    }

    /// <summary>
    /// At startup, compares the plugin files on disk with the last scan without opening
    /// any: uninstalled plugins leave the library at once, and new or updated files
    /// are offered for a scan. Nothing is opened unasked, so a live call is not disturbed.
    /// </summary>
    private async Task CheckPluginFilesAsync()
    {
        try
        {
            var token = _lifetime.Token;
            var saved = PluginScanCache.Load();
            if (saved.Count == 0) { return; }
            var roots = PluginRoots().ToList();
            var onDisk = await Task.Run(() => FindPluginBundles(roots, [], token)
                .Select(bundle => (bundle, PluginScanCache.Stamp(bundle))).ToList(), token);
            if (_closed) { return; }
            var cache = PluginScanCache.Index(saved);
            var (changed, removed) = PluginScanCache.Compare(cache, onDisk);
            if (removed.Count > 0)
            {
                var gone = removed.ToHashSet(StringComparer.OrdinalIgnoreCase);
                PluginScanCache.Save(saved.Where(item => !gone.Contains(item.Bundle)));
                var catalog = PluginCatalog.Load().Where(entry => !gone.Contains(entry.Path)).ToList();
                PluginCatalog.Save(catalog);
                ShowPluginCatalog(catalog);
            }
            _library.SetPendingFiles(changed.Count);
            EffectsEditor.SetPendingPluginFiles(changed.Count);
        }
        catch (OperationCanceledException) { }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
    }

    private static IReadOnlyList<string> ReadLines(string path)
    {
        try { return File.Exists(path) ? File.ReadAllLines(path).Where(line => line.Length > 0).ToList() : []; }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { return []; }
    }

    private static string[] FindPluginBundles(IEnumerable<string> roots, List<string> problems, CancellationToken cancellationToken)
    {
        var visited = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var bundles = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var folders = new Queue<string>(roots);
        while (folders.TryDequeue(out var folder))
        {
            cancellationToken.ThrowIfCancellationRequested();
            try
            {
                folder = Path.TrimEndingDirectorySeparator(Path.GetFullPath(folder));
                if (!visited.Add(folder) || !Directory.Exists(folder)) { continue; }
                foreach (var path in Directory.EnumerateFileSystemEntries(folder))
                {
                    cancellationToken.ThrowIfCancellationRequested();
                    var attributes = File.GetAttributes(path);
                    if ((attributes & FileAttributes.ReparsePoint) != 0) { continue; }
                    if (PluginLibrary.IsPluginFile(path)) { bundles.Add(path); }
                    else if ((attributes & FileAttributes.Directory) != 0) { folders.Enqueue(path); }
                }
            }
            catch (Exception error) when (error is ArgumentException or IOException or UnauthorizedAccessException or NotSupportedException)
            { problems.Add($"{folder} — {error.Message}"); }
        }
        return bundles.Order(StringComparer.OrdinalIgnoreCase).ToArray();
    }
    private async void OnStartClicked(object sender, RoutedEventArgs e) => await StartAudioAsync();
    private async void OnStopClicked(object sender, RoutedEventArgs e) => await StopAudioAsync();
    private Task StartAudioAsync() => RunTransportAsync("Starting audio…", async engine =>
    {
        await engine.ConfigureAudioAsync(Configuration(), _lifetime.Token);
        ShowState(await engine.StartAudioAsync(_lifetime.Token), true);
    });
    private Task StopAudioAsync() => RunTransportAsync("Stopping audio…", async engine =>
        ShowState(await engine.StopAudioAsync(_lifetime.Token), true));

    /// <summary>A start or stop, which the play button names while it is under way.</summary>
    private async Task RunTransportAsync(string doing, Func<EngineConnection, Task> command)
    {
        if (_busy) { return; }
        _pendingTransport = doing;
        try { await RunCommandAsync(command); }
        finally
        {
            _pendingTransport = null;
            UpdateTransport();
        }
    }
    private async void OnApplyClicked(object sender, RoutedEventArgs e) => await RunCommandAsync(async engine =>
        ShowState(await engine.ConfigureAudioAsync(Configuration(), _lifetime.Token), true));
    private async Task ApplyMuteAsync()
    {
        if (_showingState || _busy || _state is null) { return; }
        await RunCommandAsync(async engine =>
        {
            var settings = _state.Settings;
            ShowState(await engine.ConfigureAudioAsync(new(settings.CaptureDeviceId, settings.RenderDeviceId,
                settings.CaptureChannel, settings.GainDb, MuteButton.IsChecked == true, settings.LowLatency, settings.MonitorEnabled, settings.MonitorDeviceId), _lifetime.Token), false);
        });
    }
    private async void OnRefreshClicked(object sender, RoutedEventArgs e) => await RunCommandAsync(async engine =>
    {
        ShowDevices(await engine.ListDevicesAsync(_lifetime.Token));
        await LoadAsioDriversAsync(engine);
        FillAsioDrivers(_state?.Settings.AsioDriver);
    });

    /// <summary>Engines with "asio.choice.v1" can record through any installed ASIO driver.</summary>
    private static bool SupportsAsioChoice(EngineConnection? engine) =>
        engine?.Info.Capabilities?.Contains("asio.choice.v1") == true;

    private async Task LoadAsioDriversAsync(EngineConnection engine)
    {
        if (!SupportsAsioChoice(engine)) { _asioDrivers = []; return; }
        try { _asioDrivers = await engine.GetAsioDriversAsync(_lifetime.Token); }
        catch (EngineException) { _asioDrivers = []; }
    }

    private void FillAsioDrivers(string? saved)
    {
        var choices = AudioNotices.AsioChoices(_asioDrivers, saved);
        var filling = _fillingDevices;
        _fillingDevices = true;
        try
        {
            AsioDriverChoice.ItemsSource = choices;
            AsioDriverChoice.SelectedValue = string.IsNullOrWhiteSpace(saved) ? AudioNotices.AutomaticAsio : choices.First(c => string.Equals(c.Value, saved, StringComparison.OrdinalIgnoreCase)).Value;
        }
        finally { _fillingDevices = filling; }
        AsioDriverRow.Visibility = SupportsAsioChoice(_engine) && choices.Count > 1 ? Visibility.Visible : Visibility.Collapsed;
    }

    // ---- Title bar & bottom bar quick menus -------------------------------

    private void BuildAppMenu()
    {
        var items = AppMenuFlyout.Items;
        items.Clear();

        var connected = _engine is not null;
        var statusText = !connected
            ? "Audio engine disconnected"
            : _state?.Streams is { } s
                ? $"Running · {s.SampleRate / 1000.0:0.#} kHz"
                : _state?.Status == AudioStatus.Recovering ? "Reconnecting audio…"
                : _state?.Headphones?.Status == AudioStatus.Running ? "Headphones running"
                : _state?.Headphones?.Status == AudioStatus.Recovering ? "Waiting for headphone routing" : "Audio stopped";
        items.Add(new MenuFlyoutItem { Text = statusText, IsEnabled = false });
        items.Add(new MenuFlyoutSeparator());

        // Start and stop live in the footer. They are offered here only when
        // the user hid the footer's transport, so each action has one home.
        if (connected && HiddenFromFooter(FooterLayout.Transport))
        {
            var running = _state?.Settings.Enabled == true;
            var toggleAudio = new MenuFlyoutItem
            {
                Text = running ? "Stop audio" : "Start audio",
                Icon = new FontIcon { Glyph = running ? "\uE71A" : "\uE768" },
                IsEnabled = !_busy,
            };
            toggleAudio.Click += (_, _) => OnPlayClicked(this, new RoutedEventArgs());
            items.Add(toggleAudio);
            items.Add(new MenuFlyoutSeparator());
        }
        else if (!connected)
        {
            var reconnect = new MenuFlyoutItem { Text = "Reconnect engine", Icon = new FontIcon { Glyph = "\uE72C" } };
            reconnect.Click += async (_, _) => await ConnectAsync();
            items.Add(reconnect);
            items.Add(new MenuFlyoutSeparator());
        }

        var presetsSub = new MenuFlyoutSubItem { Text = _page == MixerPage.Headphones ? "Mic presets" : "Presets", Icon = new FontIcon { Glyph = "\uE8F1" }, IsEnabled = connected };
        AddPresetItems(presetsSub.Items, "AppMenuPreset");
        items.Add(presetsSub);

        // One item: the sections are tabs inside Settings.
        var settings = new MenuFlyoutItem { Text = "Settings", Icon = new FontIcon { Glyph = "\uE713" }, KeyboardAcceleratorTextOverride = "Ctrl+," };
        settings.Click += (_, _) => { if (SettingsSurface.Visibility != Visibility.Visible) { OnSettingsClicked(this, new RoutedEventArgs()); } };
        items.Add(settings);
        var guide = new MenuFlyoutItem { Text = "Setup guide", Icon = new FontIcon { Glyph = "\uE897" } };
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetAutomationId(guide, "SetupGuideMenuItem");
        guide.Click += (_, _) => ShowSetupGuide();
        items.Add(guide);
        items.Add(UpdateMenuItem());

        items.Add(new MenuFlyoutSeparator());

        var diag = new MenuFlyoutItem { Text = "Copy diagnostics", Icon = new FontIcon { Glyph = "\uE8C8" } };
        diag.Click += (_, _) => OnCopyDiagnosticsClicked(this, new RoutedEventArgs());
        items.Add(diag);

        items.Add(new MenuFlyoutSeparator());
        var quit = new MenuFlyoutItem { Text = "Quit yap", Icon = new FontIcon { Glyph = "\uE8BB" } };
        ToolTipService.SetToolTip(quit, "Close the window and release shortcuts. Use Stop audio and exit in the tray to stop the engine too.");
        quit.Click += async (_, _) => await DismissWindowAsync(keepShortcuts: false);
        items.Add(quit);
    }

    private async void OnCableMenuClosed(object? sender, object e)
    {
        EffectsEditor.SetOverlayOpen(false);
        var action = _afterCableMenuCloses;
        _afterCableMenuCloses = null;
        if (action is not null && !_closed) { await action(); }
    }

    private async Task SelectComboChoiceAsync(Microsoft.UI.Xaml.Controls.ComboBox combo, string? id)
    {
        if (_engine is null || _busy) { return; }
        var choices = ((IEnumerable<DeviceChoice>?)combo.ItemsSource)?.ToList();
        if (choices is null) { return; }
        var idx = choices.FindIndex(d => d.Id == id);
        if (idx < 0) { return; }
        _showingState = true;
        try { combo.SelectedIndex = idx; }
        finally { _showingState = false; }
        await RunCommandAsync(async engine => ShowState(await engine.ConfigureAudioAsync(Configuration(), _lifetime.Token), true));
    }

    private async Task SetEnginePresetAsync(EnginePreset preset)
    {
        if (_engine is null || _busy) { return; }
        _showingState = true;
        try { EnginePresetChoice.SelectedIndex = preset == EnginePreset.Custom ? 1 : 0; }
        finally { _showingState = false; }
        UpdateEngineControls();
        await RunCommandAsync(async engine => ShowState(await engine.ConfigureAudioAsync(Configuration(), _lifetime.Token), true));
    }

    private void ShowAsioActions(AudioState state)
    {
        var driver = SupportsAsioChoice(_engine) ? AudioNotices.AsioPanelDriver(state.Streams, state.Settings) : null;
        AsioActions.Visibility = driver is null ? Visibility.Collapsed : Visibility.Visible;
        // A short label, so both buttons fit narrow windows; the notice above names the driver.
        var name = driver is null ? "Open ASIO control panel" : $"Open {driver} control panel";
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(AsioPanelButton, name);
        ToolTipService.SetToolTip(AsioPanelButton, name);
        AsioRetryButton.Visibility = AudioNotices.CanRetryAsio(state.Streams) ? Visibility.Visible : Visibility.Collapsed;
    }

    private async void OnAsioPanelClicked(object sender, RoutedEventArgs e)
    {
        if (_engine is not { } engine) { return; }
        try { await engine.OpenAsioPanelAsync(_lifetime.Token); }
        catch (Exception error) when (IsConnectionError(error))
        {
            if (!_closed) { ShowError(error); }
        }
    }

    private async void OnAsioRetryClicked(object sender, RoutedEventArgs e) => await RunCommandAsync(async engine =>
        ShowState(await engine.RetryAsioAsync(_lifetime.Token), false));
    private async void OnReconnectClicked(object sender, RoutedEventArgs e) => await ConnectAsync();
    private async void OnClosed(object sender, WindowEventArgs args)
    {
        _closed = true;
        _tintSaveTimer.Stop();
        _updateTimer.Stop();
        _guideQuietTimer.Stop();
        QueueUpdateOnExit();
        if (Root.XamlRoot is { } xr)
        {
            // Resize accepts outer-window pixels; persisting client dimensions
            // would shrink the window by its border on every launch.
            _preferences = _preferences with { Width = AppWindow.Size.Width / xr.RasterizationScale, Height = AppWindow.Size.Height / xr.RasterizationScale };
            SavePreferences();
        }
        EffectsEditor.CloseEditors();
        _headphoneView?.Editor.CloseEditors();
        _appearance.Close();
        _hotkeys?.Dispose();
        _pushToTalkTail?.Stop();
        await _lifetime.CancelAsync();
        await DisconnectAsync();
    }
}

public sealed record DeviceChoice(string? Id, string Name);
