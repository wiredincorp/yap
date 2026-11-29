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
    private UiPreferences _preferences = UiPreferences.Load();
    private bool _preferencesReady;
    private bool _fillingDevices;
    private readonly CableRouting _cableRouting;
    private EngineConnection? _engine;
    private AudioState? _state;
    private bool _busy;
    /// <summary>The chain being edited: draft, acknowledgments, external state and replacement.</summary>
    private readonly ChainDraft _chain = new();
    private bool _showingState;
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

    public MainWindow()
    {
        InitializeComponent();
        _appearance = new WindowAppearance(this);
        _tintSaveTimer.Tick += (_,_) => { _tintSaveTimer.Stop(); SavePreferences(); };
        var settingsShortcut = new Microsoft.UI.Xaml.Input.KeyboardAccelerator
        { Key = (Windows.System.VirtualKey)0xBC /* VK_OEM_COMMA */, Modifiers = Windows.System.VirtualKeyModifiers.Control };
        settingsShortcut.Invoked += (_, e) => { OnSettingsClicked(this, new RoutedEventArgs()); e.Handled = true; };
        Root.KeyboardAccelerators.Add(settingsShortcut);
        var escape = new Microsoft.UI.Xaml.Input.KeyboardAccelerator { Key = Windows.System.VirtualKey.Escape };
        escape.Invoked += (_, e) =>
        {
            if (SettingsSurface.Visibility == Visibility.Visible) { OnSettingsClicked(this, new RoutedEventArgs()); SettingsButton.Focus(FocusState.Keyboard); e.Handled = true; }
            else if (MixerTabs.Visibility == Visibility.Visible && EffectsTab.IsChecked != true) { EffectsTab.IsChecked = true; e.Handled = true; }
        };
        Root.KeyboardAccelerators.Add(escape);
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
        DensityChoice.SelectedItem = _preferences.Density;
        EditorChoice.SelectedItem = _preferences.Editor;
        PluginPaths.Text = _preferences.PluginPaths;
        ShowVersion();
        InputMeterHost.Content = _input;
        OutputMeterHost.Content = _output;
        PluginLibraryHost.Content = _library;
        var catalog = PluginCatalog.Load();
        EffectsEditor.AvailablePlugins = catalog;
        _library.SetEntries(catalog);
        try { if (File.Exists(ScanProblemsFile)) { _library.SetProblems(File.ReadAllLines(ScanProblemsFile).Where(l => l.Length > 0).ToList()); } }
        catch (IOException) { }
        _library.AddRequested += (_, entry) =>
        {
            EffectsEditor.Add(new EffectConfig { Kind = EffectKind.Plugin, Plugin = entry.ToPluginRef() });
            if (SettingsSurface.Visibility == Visibility.Visible) { OnSettingsClicked(this, new RoutedEventArgs()); }
        };
        ICableEndpoints endpoints = UiTestSession.CableEndpointsFile is { } snapshot
            ? new SimulatedCableEndpoints(snapshot)
            : new LiveCableEndpoints();
        var cableEngine = new CableEngine(this);
        _cableRouting = new(endpoints, cableEngine, cableEngine, _lifetime.Token);
        CableCard.BindRouting(_cableRouting);
        CableCard.ChooseInput = OpenInputPicker;
        CableCard.StatusChanged += (_, _) => { UpdateCableHint(); UpdateCableSwitch(); };
        CableSwitchMenu.Opening += (_, _) => { EffectsEditor.SetOverlayOpen(true); BuildCableMenu(); };
        CableSwitchMenu.Closed += (_, _) => EffectsEditor.SetOverlayOpen(false);
        CableHint.Closed += (_, e) =>
        {
            if (e.Reason == InfoBarCloseReason.CloseButton) { _preferences = _preferences with { CableHintDismissed = true }; SavePreferences(); }
            UpdateNotices();
        };
        EffectsEditor.ListWidth = _preferences.ChainWidth;
        EffectsEditor.ListWidthChanged += (_, width) => { _preferences = _preferences with { ChainWidth = width }; SavePreferences(); };
        // Narrow layout: opening an effect from the list shows the Editor view.
        EffectsEditor.EditRequested += (_, _) => ShowMixerTab(EditorTab);
        EffectsEditor.ScanRequested += (_, _) =>
        {
            ShowSettingsTab(PluginsTab);
            OnInspectPluginsClicked(this, new RoutedEventArgs());
        };
        // Native plugin editors are windows; hide them while a dropdown or flyout could overlap.
        foreach (var combo in new[] { CaptureDevice, RenderDevice, PresetChoice })
        {
            combo.DropDownOpened += (_, _) => EffectsEditor.SetOverlayOpen(true);
            combo.DropDownClosed += (_, _) => EffectsEditor.SetOverlayOpen(false);
        }
        PresetFlyout.Opening += (_, _) => EffectsEditor.SetOverlayOpen(true);
        PresetFlyout.Closed += (_, _) => EffectsEditor.SetOverlayOpen(false);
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
        EffectsEditor.PluginRetryRequested += OnPluginRetryRequested;
        Root.Loaded += (_, _) =>
        {
            Root.XamlRoot.Changed += (_, _) => AdaptLayout();
            AdaptLayout();
        };
        AboutScroll.SizeChanged += (_,_) => AdaptLayout();
        EngineError.Closed += (_, _) => UpdateNotices();
        AudioControls.SizeChanged += (_, _) => FitRouting();
        Closed += OnClosed;
        _ = ConnectAsync();
    }

    [System.Runtime.InteropServices.DllImport("user32.dll")]
    private static extern uint GetDpiForWindow(IntPtr window);

    private void SetTransportEnabled(bool enabled)
    {
        MonitorButton.IsEnabled = MuteButton.IsEnabled = enabled;
        StartButton.IsEnabled = enabled && !(_state?.Settings.Enabled ?? false);
        StopButton.IsEnabled = enabled && (_state?.Settings.Enabled ?? false);
    }

    private async Task ConnectAsync()
    {
        if (_busy || _closed) { return; }
        _busy = true;
        AudioControls.IsEnabled = false;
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
            ShowDevices(await engine.ListDevicesAsync(_lifetime.Token));
            var state = await engine.GetAudioStateAsync(_lifetime.Token);
            ShowState(state, true);
            _chain.Connect(state);
            ShowPresets(await engine.ListPresetsAsync(_lifetime.Token));
            _engineVersion = engine.Info.Version;
            ShowVersion();
            EngineError.IsOpen = false;
            UpdateNotices();
        }
        catch (Exception error) when (IsConnectionError(error))
        {
            if (!_closed) { ShowError(error); }
            await DisconnectAsync();
        }
        finally
        {
            _busy = false;
            AudioControls.IsEnabled = _engine is not null && !_closed;
            SetChainEnabled(AudioControls.IsEnabled);
            SetTransportEnabled(AudioControls.IsEnabled);
            QueuePendingChain();
        }
    }

    private async Task RunCommandAsync(Func<EngineConnection, Task> command)
    {
        if (_busy || _engine is not { } engine || _closed) { return; }
        _busy = true;
        AudioControls.IsEnabled = false;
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
            AudioControls.IsEnabled = _engine is not null && !_closed;
            SetChainEnabled(AudioControls.IsEnabled);
            SetTransportEnabled(AudioControls.IsEnabled);
            QueuePendingChain();
        }
    }

    /// <summary>An edit that waited for another command, or arrived during the last chain reply, goes next.</summary>
    private void QueuePendingChain()
    {
        if (_chain.HasPendingUpdate && !_closed) { DispatcherQueue.TryEnqueue(ApplyPendingChain); }
    }

    private async void ApplyPendingChain()
    {
        if (_closed || !_chain.HasPendingUpdate) { return; }
        await RunCommandAsync(async engine =>
        {
            if (await _chain.ApplyAsync(chain => engine.SetChainAsync(chain, _lifetime.Token)) is not { } state) { return; }
            _state = state;
            ShowChainMessage(string.Empty);
        });
    }

    private static bool IsConnectionError(Exception error) =>
        error is EngineException or EngineStartException or IOException or TimeoutException or OperationCanceledException;

    private void ShowError(Exception error)
    {
        EngineError.Message = error is OperationCanceledException ? "The engine request timed out. Reconnect to try again." : error.Message;
        EngineError.IsOpen = true;
        UpdateNotices();
    }

    /// <summary>The notice area takes space only while something is shown.</summary>
    private void UpdateNotices()
    {
        var any = EngineError.IsOpen || AudioProblemBar.IsOpen || PluginsPaused.IsOpen || CableHint.IsOpen || ChainMessage.Visibility == Visibility.Visible;
        Notices.Visibility = any ? Visibility.Visible : Visibility.Collapsed;
    }

    /// <summary>
    /// Until yap sends to a virtual cable, no other app can hear it. Say so on
    /// the mixer, once, with the way to fix it; the user can dismiss it for good.
    /// </summary>
    private void UpdateCableHint()
    {
        var show = CableSetup.ShowMixerHint(_engine is not null, _preferences.CableHintDismissed,
            UiTestSession.ShowsMachineNotices, CableCard.Status);
        if (CableHint.IsOpen != show) { CableHint.IsOpen = show; }
        UpdateNotices();
    }

    private void OnCableHintClicked(object sender, RoutedEventArgs e) => ShowSettingsTab(AudioTab);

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
            input, state.Status == AudioStatus.Stopped ? null : state.Error);
    }

    /// <summary>Back to the mixer with the Input list open.</summary>
    private void OpenInputPicker()
    {
        if (SettingsSurface.Visibility == Visibility.Visible) { OnSettingsClicked(this, new RoutedEventArgs()); }
        ShowMixerTab(RoutingTab);
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
        {
            CaptureDevice.Focus(FocusState.Programmatic);
            CaptureDevice.IsDropDownOpen = true;
        });
    }

    /// <summary>The switcher beside Output names the cable in use and turns accent while other apps hear yap.</summary>
    private void UpdateCableSwitch()
    {
        var status = CableCard.Status;
        var text = status switch
        {
            { Working: true, Cable: { } cable } => $"Virtual microphone: other apps hear yap through {cable.Name}",
            { Stage: CableStage.Routed, Cable: { } cable } => $"Virtual microphone: {cable.Name} needs attention",
            { Stage: CableStage.NoCable } => "Virtual microphone: no cable installed",
            _ => "Virtual microphone: not in use",
        };
        ToolTipService.SetToolTip(CableSwitch, text);
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(CableSwitch, text);
        // The same colours as the audio status dot: running, needs attention.
        if (status is { Working: true }) { CableSwitchIcon.Foreground = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 166, 255, 0)); }
        else if (status is { Stage: CableStage.Routed }) { CableSwitchIcon.Foreground = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 255, 196, 0)); }
        else { CableSwitchIcon.ClearValue(IconElement.ForegroundProperty); }
    }

    /// <summary>
    /// Every cable Windows has, turned on or off, one click from the mixer.
    /// Choosing one does what the card's "Use this cable" does.
    /// </summary>
    private void BuildCableMenu()
    {
        var items = CableSwitchMenu.Items;
        items.Clear();
        var render = CurrentRenderId;
        var cables = CableCard.Cables;
        var inUse = CableSetup.InUse(cables, render);
        var ready = _engine is not null && !CableCard.Busy;
        if (cables.Count == 0)
        {
            items.Add(new MenuFlyoutItem { Text = CableCard.Status is null ? "Looking for virtual cables…" : "No virtual cable is installed", IsEnabled = false });
        }
        else
        {
            items.Add(new MenuFlyoutItem { Text = "Other apps hear yap through", IsEnabled = false });
            foreach (var cable in cables)
            {
                var item = new RadioMenuFlyoutItem
                {
                    Text = cable.Enabled ? cable.Name : $"{cable.Name} (turned off)",
                    GroupName = "VirtualCable",
                    IsChecked = cable == inUse,
                    IsEnabled = ready,
                };
                ToolTipService.SetToolTip(item, CableSetup.Describe(cable, render));
                item.Click += async (_, _) => await SwitchCableAsync(cable);
                items.Add(item);
            }
        }
        items.Add(new MenuFlyoutSeparator());
        if (inUse is not null)
        {
            var back = new MenuFlyoutItem { Text = $"Stop: send to {DeviceName(_cableRouting.OutputAfterCable)}", IsEnabled = ready, Icon = new FontIcon { Glyph = "" } };
            Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(back, "Stop sending to other apps");
            back.Click += async (_, _) => await StopCableAsync();
            items.Add(back);
        }
        var setup = new MenuFlyoutItem { Text = cables.Count == 0 ? "Set up a virtual microphone…" : "Virtual microphone settings…", Icon = new FontIcon { Glyph = "" } };
        setup.Click += (_, _) => ShowSettingsTab(AudioTab);
        items.Add(setup);
    }

    private async Task SwitchCableAsync(Cable cable)
    {
        var change = await _cableRouting.UseAsync(cable);
        // Choosing the cable in use again leads to its checklist when something needs attention.
        if (change.Outcome == CableOutcome.AlreadyInUse)
        {
            if (CableCard.Status is not { Working: true }) { ShowSettingsTab(AudioTab); }
            return;
        }
        // The card shows what went wrong and offers the fixes.
        await CableCard.PresentResultAsync(change.Problem, changedWindows: true);
        if (change.Outcome == CableOutcome.Failed) { ShowSettingsTab(AudioTab); }
    }

    private string DeviceName(string? id) =>
        ((IEnumerable<DeviceChoice>?)RenderDevice.ItemsSource)?.FirstOrDefault(choice => choice.Id == id)?.Name
        ?? (id is null ? "Windows default" : "the previous output");

    private async Task StopCableAsync()
    {
        var change = await _cableRouting.StopAsync();
        await CableCard.PresentResultAsync(change.Problem);
        if (change.Problem is not null) { ShowSettingsTab(AudioTab); }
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
        AboutVersion.Text = connected ? $"Version {app} · engine {_engineVersion}" : $"Version {app}";
        UpdateAudioStatus();
    }

    private void UpdateAudioStatus()
    {
        var status = _engine is null ? "Audio engine disconnected" : _state?.Status switch
        {
            AudioStatus.Running => "Audio running",
            AudioStatus.Recovering => "Reconnecting audio…",
            _ => "Audio stopped",
        };
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(StatusIndicator, status);
        ToolTipService.SetToolTip(StatusIndicator, string.IsNullOrEmpty(_engineVersion) ? status : $"{status} · engine {_engineVersion}");
    }

    private AudioConfiguration Configuration() => new(
        CaptureDevice.SelectedValue as string, RenderDevice.SelectedValue as string,
        double.IsFinite(CaptureChannel.Value) && CaptureChannel.Value >= 1 ? (int)CaptureChannel.Value - 1 : null,
        double.IsFinite(GainDb.Value) ? (float)GainDb.Value : 0, MuteButton.IsChecked == true, LowLatency.IsChecked == true, MonitorButton.IsChecked == true, MonitorDevice.SelectedValue as string);

    private void ShowDevices(DeviceList list)
    {
        _fillingDevices = true;
        try
        {
            FillDevices(CaptureDevice, list, DataFlow.Capture, _state?.Settings.CaptureDeviceId);
            FillDevices(RenderDevice, list, DataFlow.Render, _state?.Settings.RenderDeviceId);
            FillDevices(MonitorDevice, list, DataFlow.Render, _state?.Settings.MonitorDeviceId);
        }
        finally { _fillingDevices = false; }
        _defaultCaptureId = list.Devices.FirstOrDefault(device => device.Flow == DataFlow.Capture && device.IsDefault)?.Id;
        UpdateCableAudio();
        // A cable that was just installed or turned on shows up as a device change.
        _ = CableCard.RefreshAsync();
    }

    private static void FillDevices(Microsoft.UI.Xaml.Controls.ComboBox combo, DeviceList list, DataFlow flow, string? configured)
    {
        var selected = combo.SelectedValue as string ?? configured;
        var choices = new List<DeviceChoice> { new(null, "Windows default") };
        choices.AddRange(list.Devices.Where(d => d.Flow == flow).OrderBy(d => d.Name).Select(d => new DeviceChoice(d.Id, d.Name)));
        if (selected is not null && !choices.Any(d => d.Id == selected)) { choices.Add(new(selected, "Selected device (unavailable)")); }
        combo.ItemsSource = choices;
        combo.SelectedIndex = Math.Max(0, choices.FindIndex(d => d.Id == selected));
    }

    private void ShowState(AudioState state, bool updateControls)
    {
        _state = state;
        UpdateCableAudio();
        EffectsEditor.ActiveSampleRate = state.Streams?.SampleRate;
        _chain.Observe(state);
        EffectsEditor.ShowPluginStatus(state, SupportsPluginRetry(_engine));
        PluginsPaused.IsOpen = state.PluginsSuspended is not null;
        PluginsPaused.Message = state.PluginsSuspended ?? string.Empty;
        UpdateAudioStatus();
        AudioProblemBar.Message = state.Error ?? state.MonitorError ?? string.Empty;
        AudioProblemBar.IsOpen = state.Error is not null || state.MonitorError is not null;
        AudioProblemBar.Severity = state.Error is not null ? InfoBarSeverity.Error : InfoBarSeverity.Warning;
        UpdateNotices();
        StatusIndicator.Foreground = new SolidColorBrush(state.Status switch
        {
            AudioStatus.Running => Windows.UI.Color.FromArgb(255, 166, 255, 0),
            AudioStatus.Recovering => Windows.UI.Color.FromArgb(255, 255, 196, 0),
            _ => Windows.UI.Color.FromArgb(255, 128, 128, 128),
        });
        StartButton.IsEnabled = !_busy && !state.Settings.Enabled;
        StopButton.IsEnabled = !_busy && state.Settings.Enabled;
        if (state.Streams is { } streams)
        {
            var captureMs = streams.Capture.PeriodFrames * 1000.0 / streams.SampleRate;
            var renderMs = streams.Render.PeriodFrames * 1000.0 / streams.SampleRate;
            var periods = Math.Abs(captureMs - renderMs) < 0.05 ? $"{captureMs:0.#} ms periods" : $"{captureMs:0.#}/{renderMs:0.#} ms periods";
            StreamDetails.Text = $"{streams.SampleRate / 1000.0:0.#} kHz · {periods}" +
                (streams.Capture.NativeFormat && streams.Render.NativeFormat ? "" : " · converted");
            ToolTipService.SetToolTip(StreamDetails, $"{streams.Capture.DeviceName} → {streams.Render.DeviceName}");
        }
        else { StreamDetails.Text = string.Empty; _input.Reset(); _output.Reset(); Counters.Text = string.Empty; }
        if (!updateControls) { return; }
        _showingState = true;
        try
        {
            SelectDevice(CaptureDevice, state.Settings.CaptureDeviceId);
            SelectDevice(RenderDevice, state.Settings.RenderDeviceId);
            SelectDevice(MonitorDevice, state.Settings.MonitorDeviceId);
            CaptureChannel.Value = state.Settings.CaptureChannel is { } channel ? channel + 1 : 0;
            GainDb.Value = state.Settings.GainDb;
            LowLatency.IsChecked = state.Settings.LowLatency;
            MuteButton.IsChecked = state.Settings.Muted;
            MonitorButton.IsChecked = state.Settings.MonitorEnabled;
        }
        finally { _showingState = false; }
    }

    private static void SelectDevice(Microsoft.UI.Xaml.Controls.ComboBox combo, string? id)
    {
        var choices = ((IEnumerable<DeviceChoice>?)combo.ItemsSource)?.ToList() ?? [];
        if (id is not null && !choices.Any(d => d.Id == id))
        {
            choices.Add(new(id, "Selected device (unavailable)"));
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
        PresetChoice.IsEnabled = PresetMenu.IsEnabled = enabled;
    }

    private void ShowChainMessage(string text)
    {
        ChainMessage.Text = text;
        ChainMessage.Visibility = string.IsNullOrEmpty(text) ? Visibility.Collapsed : Visibility.Visible;
        UpdateNotices();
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

    private void OnAudioMetersChanged(object? sender, AudioMeters meters) => DispatcherQueue.TryEnqueue(() =>
    {
        if (_closed || !ReferenceEquals(sender, _engine) || !meters.Running || _state?.Status != AudioStatus.Running) { return; }
        _input.Push(20 * Math.Log10(Math.Max(meters.InputPeak, 1e-7)));
        _output.Push(20 * Math.Log10(Math.Max(meters.OutputPeak, 1e-7)));
        Counters.Text = $"≈{meters.LatencyMs:0} ms · {meters.Underruns} underruns · {meters.CaptureGlitches} gaps · {meters.DroppedFrames} dropped";
        ToolTipService.SetToolTip(Counters, $"≈{meters.LatencyMs:0} ms buffered: an estimate, not measured round-trip latency.\n{meters.Underruns} output underruns · {meters.CaptureGlitches} capture gaps · {meters.DroppedFrames} dropped frames");
    });

    private void OnEngineDisconnected(object? sender, EventArgs e) => DispatcherQueue.TryEnqueue(async () =>
    {
        if (_closed || !ReferenceEquals(sender, _engine)) { return; }
        await DisconnectAsync();
        AudioControls.IsEnabled = false;
        SetChainEnabled(false);
        SetTransportEnabled(false);
        ShowVersion();
        if (_state is { } state) { ShowState(state with { Status = AudioStatus.Stopped, Streams = null }, false); }
        ShowError(new IOException("The audio engine stopped. Reconnect to restart it."));
    });

    private async Task DisconnectAsync()
    {
        if (_engine is not { } engine) { return; }
        _engine = null;
        _chain.Disconnect();
        engine.DevicesChanged -= OnDevicesChanged;
        engine.AudioStateChanged -= OnAudioStateChanged;
        engine.AudioMetersChanged -= OnAudioMetersChanged;
        engine.PluginParametersChanged -= OnPluginParametersChanged;
        engine.PluginEditorChanged -= OnPluginEditorChanged;
        engine.PluginEditorResized -= OnPluginEditorResized;
        engine.Disconnected -= OnEngineDisconnected;
        EffectsEditor.Plugins = null;
        await engine.DisposeAsync();
    }

    private void ShowPresets(PresetList presets)
    {
        var selected = PresetChoice.SelectedItem as string;
        PresetChoice.ItemsSource = presets.Names;
        PresetChoice.SelectedItem = presets.Names.Contains(selected ?? "") ? selected : presets.Names.FirstOrDefault();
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
        PresetChoice.SelectedItem = PresetName.Text;
        ShowChainMessage("Applied chain saved as a preset.");
    });

    private async void OnLoadPresetClicked(object sender, RoutedEventArgs e) => await RunCommandAsync(async engine =>
    {
        if (PresetChoice.SelectedItem is not string name) { return; }
        if (await _chain.ReplaceAsync(() => engine.LoadPresetAsync(name, _lifetime.Token)) is not { } state) { return; }
        ShowState(state, false);
        ShowChainMessage($"Loaded {name}. Device, monitor volume and mute settings were preserved.");
    });

    private async void OnExportPresetClicked(object sender, RoutedEventArgs e) => await RunCommandAsync(async engine =>
    {
        if (PresetChoice.SelectedItem is not string name) { return; }
        PresetJson.Text = (await engine.ExportPresetAsync(name, _lifetime.Token)).Json;
        ShowChainMessage("Preset JSON exported below.");
    });

    private async void OnImportPresetClicked(object sender, RoutedEventArgs e) => await RunCommandAsync(async engine =>
    {
        ShowPresets(await engine.ImportPresetAsync(PresetJson.Text, _lifetime.Token));
        ShowChainMessage("Preset imported. Select it and Load preset to apply it.");
    });

    private async void OnRoutingChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_fillingDevices || _showingState || _engine is null || _busy) { return; }
        await RunCommandAsync(async engine => ShowState(await engine.ConfigureAudioAsync(Configuration(), _lifetime.Token), true));
    }

    private async void OnPresetChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_busy || _engine is null || PresetChoice.SelectedItem is not string) { return; }
        OnLoadPresetClicked(sender, new RoutedEventArgs());
        await Task.CompletedTask;
    }

    private async void OnMuteClicked(object sender, RoutedEventArgs e)
    {
        await ApplyMuteAsync();
    }

    private async void OnMonitorClicked(object sender, RoutedEventArgs e)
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
        var settings = SettingsSurface.Visibility != Visibility.Visible;
        SettingsSurface.Visibility = settings ? Visibility.Visible : Visibility.Collapsed;
        SettingsGlyph.Glyph = settings ? "\uE80F" : "\uE713";
        MixerSurface.Visibility = settings ? Visibility.Collapsed : Visibility.Visible;
        UpdateMixerView();
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(SettingsButton, settings ? "Return to mixer" : "Open settings");
        ToolTipService.SetToolTip(SettingsButton, settings ? "Mixer (Esc)" : "Settings (Ctrl+,)");
    }

    private void OnSettingsTabChanged(SelectorBar sender, SelectorBarSelectionChangedEventArgs e)
    {
        var selected = sender.SelectedItem;
        SettingsScroll.Visibility = selected == AppearanceTab ? Visibility.Visible : Visibility.Collapsed;
        AudioScroll.Visibility = selected == AudioTab ? Visibility.Visible : Visibility.Collapsed;
        PluginsScroll.Visibility = selected == PluginsTab ? Visibility.Visible : Visibility.Collapsed;
        AboutScroll.Visibility = selected == AboutButton ? Visibility.Visible : Visibility.Collapsed;
        if (_preferencesReady) { AdaptLayout(); }
    }

    private void OnAppearanceChanged(object sender, SelectionChangedEventArgs e)
    {
        if (!_preferencesReady) { return; }
        _preferences = _preferences with
        {
            Theme = ThemeChoice.SelectedItem as string ?? "Dark",
            Background = BackgroundChoice.SelectedItem as string ?? "Solid",
            Scale = ScaleChoice.SelectedIndex switch { 1 => 125, 2 => 150, _ => 0 },
            Density = DensityChoice.SelectedItem as string ?? "Compact",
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
        else { TintHex.Focus(FocusState.Programmatic); }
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
        var highContrast = HighContrast;
        var contrastBackground = highContrast ? _systemUi.GetColorValue(Windows.UI.ViewManagement.UIColorType.Background) : default;
        BackdropStatus.Text = _appearance.Apply(Root,_preferences,light,highContrast,contrastBackground);
        TintPresetChoice.IsEnabled = TintHex.IsEnabled = TintStrength.IsEnabled = _preferences.Background != "Solid" && !highContrast;
        ApplyTintButton.IsEnabled = TintHex.IsEnabled && UiPreferences.TryNormalizeTint(TintHex.Text,out _);
        TintStrengthText.Text = $"{_preferences.TintStrength}%";
        Footer.Background = new SolidColorBrush(highContrast ? contrastBackground : light ? Windows.UI.Color.FromArgb(160, 237, 238, 232) : Windows.UI.Color.FromArgb(130, 30, 32, 30));
        var accent = highContrast ? _systemUi.GetColorValue(Windows.UI.ViewManagement.UIColorType.Foreground) : Windows.UI.Color.FromArgb(255,166,255,0);
        var onAccent = highContrast ? contrastBackground : Microsoft.UI.Colors.Black;
        foreach (var key in new[] {"CheckBoxCheckBackgroundFillChecked","CheckBoxCheckBackgroundFillCheckedPointerOver","CheckBoxCheckBackgroundStrokeChecked","ToggleButtonBackgroundChecked","ToggleButtonBackgroundCheckedPointerOver","ProgressBarForeground"})
        { Application.Current.Resources[key] = new SolidColorBrush(accent); }
        foreach (var key in new[] {"CheckBoxCheckGlyphForegroundChecked","ToggleButtonForegroundChecked"})
        { Application.Current.Resources[key] = new SolidColorBrush(onAccent); }
        var sliderAccent=highContrast?accent:light?Windows.UI.Color.FromArgb(255,63,99,0):accent;
        foreach(var key in new[]{"SliderThumbBackground","SliderThumbBackgroundPointerOver","SliderThumbBackgroundPressed","SliderTrackValueFill","SliderTrackValueFillPointerOver","SliderTrackValueFillPressed"})
        {Application.Current.Resources[key]=new SolidColorBrush(sliderAccent);}
        EffectsEditor.ApplyPresentation(light ? ElementTheme.Light : ElementTheme.Dark, _preferences.Scale == 0 ? 1 : _preferences.Scale / 100.0, _preferences, highContrast, contrastBackground);
        if (_engine is { } engine) { WindowAppearance.ApplyPluginCaptions(engine.Info.Pid, _preferences, light, highContrast); }
        EffectsEditor.PreferPopOut = _preferences.Editor == "Pop out";
        EffectsEditor.Comfortable = _preferences.Density == "Comfortable";
        AdaptLayout();
    }

    private void AdaptLayout()
    {
        if (Root.XamlRoot is not { } xr) { return; }
        var policy = LayoutPolicy.FromViewport(xr.Size.Width, xr.Size.Height, _preferences.Scale);
        var scale = policy.Scale;
        Root.HorizontalAlignment = HorizontalAlignment.Left; Root.VerticalAlignment = VerticalAlignment.Top;
        Root.Width = xr.Size.Width / scale; Root.Height = xr.Size.Height / scale;
        Root.RenderTransform = new ScaleTransform { ScaleX = scale, ScaleY = scale };
        var width = Root.Width;
        const double gutter = 16;

        // Title bar: routing and presets share it with the name when they fit.
        // Narrower windows give routing its own row below; the narrowest move
        // routing and presets to the Routing view of the segmented control.
        var tabs = policy.Tabs;
        var inline = policy.InlineRouting;
        // Reserve the caption buttons' width (reported in physical pixels).
        CaptionSpace.Width = new GridLength(Math.Max(0, AppWindow.TitleBar.RightInset / xr.RasterizationScale / scale));
        Place(AudioControls, tabs ? RoutingPageBody : inline ? HeaderRouting : RoutingRow, 0);
        Place(PresetHeader, tabs ? RoutingPageBody : HeaderPresets, 1);
        RoutingRow.Visibility = !tabs && !inline ? Visibility.Visible : Visibility.Collapsed;
        MixerTabs.Visibility = tabs ? Visibility.Visible : Visibility.Collapsed;
        PresetIcon.Visibility = tabs ? Visibility.Visible : Visibility.Collapsed;
        PresetChoice.Width = tabs ? double.NaN : width < 1000 ? 136 : 176;
        // The Routing view's card: the window's width on a phone-sized window, at most 480 px.
        RoutingViewCard.Width = Math.Min(480, Math.Max(240, width - 2 * gutter));
        FitRouting();
        var stack = policy.StackRouting;
        Grid.SetRow(OutputPicker, stack ? 1 : 0); Grid.SetColumn(OutputPicker, stack ? 0 : 1);
        Grid.SetColumnSpan(InputPicker, stack ? 2 : 1); Grid.SetColumnSpan(OutputPicker, stack ? 2 : 1);
        RoutingGrid.RowSpacing = stack ? 12 : 0;
        UpdateMixerView();
        QueueTitleBarRegions();

        // Footer: the meters take the free width. Details show when there is
        // room for them too; the transport gets its own row only when narrow,
        // where its buttons keep only their icons.
        var wrapFooter = policy.WrapFooter;
        Grid.SetRow(Transport, wrapFooter ? 1 : 0); Grid.SetColumn(Transport, wrapFooter ? 0 : 2);
        Grid.SetColumnSpan(Transport, wrapFooter ? 3 : 1);
        Footer.RowSpacing = wrapFooter ? 12 : 0;
        Transport.HorizontalAlignment = wrapFooter ? HorizontalAlignment.Right : HorizontalAlignment.Stretch;
        Details.Visibility = policy.ShowMetadata ? Visibility.Visible : Visibility.Collapsed;
        Counters.Visibility = policy.ShowCounters ? Visibility.Visible : Visibility.Collapsed;
        // Without room for the details column, the counters move under the
        // meters so underruns and dropped frames stay visible on narrow windows.
        var countersHost = policy.ShowMetadata ? Details : MeterPanel;
        if (Counters.Parent is Panel current && current != countersHost)
        {
            current.Children.Remove(Counters);
            countersHost.Children.Add(Counters);
        }
        Grid.SetColumnSpan(MeterPanel, wrapFooter ? 3 : policy.ShowMetadata ? 1 : 2);
        foreach (var label in new[] { MonitorLabel, MuteLabel, StartLabel, StopLabel })
        {
            label.Visibility = policy.CompactTransport ? Visibility.Collapsed : Visibility.Visible;
        }
        foreach (var button in new Control[] { MonitorButton, MuteButton, StartButton, StopButton })
        {
            if (policy.CompactTransport) { button.Width = 44; button.Padding = new Thickness(0); }
            else { button.ClearValue(FrameworkElement.WidthProperty); button.ClearValue(Control.PaddingProperty); }
        }

        EffectsEditor.LogicalWidth = Math.Max(240, width - 2 * gutter);

        // Settings: cards flow into as many columns as fit, left-aligned with the section bar.
        LayoutCards(SettingsBody, width, ThemeCard, TintCard, LayoutCard, EditingCard);
        LayoutCards(AudioSettingsBody, width, RoutingCard, VirtualMicCard);
        AboutBody.MinHeight = Math.Max(320, AboutScroll.ActualHeight);
        CreatorName.FontSize = Math.Clamp(width / 16, 32, 56);
    }

    /// <summary>
    /// Inline pickers fill the header's free space up to 400 px each, then stay
    /// beside the name instead of floating in the middle of a wide header.
    /// </summary>
    private void FitRouting()
    {
        var inline = HeaderRouting.Children.Contains(AudioControls);
        var available = AudioControls.ActualWidth;
        RoutingGrid.HorizontalAlignment = HorizontalAlignment.Left;
        RoutingGrid.Width = !inline || available <= 0 ? double.NaN : Math.Min(available, 2 * 400 + 12);
        if (!inline) { RoutingGrid.HorizontalAlignment = HorizontalAlignment.Stretch; }
    }

    /// <summary>Controls that can sit in the title bar; everything else there drags the window.</summary>
    private FrameworkElement[] TitleBarControls => [CaptureDevice, RenderDevice, CableSwitch, PresetChoice, PresetMenu, SettingsButton];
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
        foreach (var control in TitleBarControls)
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
        foreach (var panel in new Panel[] { HeaderRouting, HeaderPresets, RoutingRow, RoutingPageBody })
        {
            if (panel != target) { panel.Children.Remove(element); }
        }
        target.Children.Insert(Math.Min(index, target.Children.Count), element);
    }

    /// <summary>Which mixer view shows: both side by side, or the one chosen in the segmented control.</summary>
    private void UpdateMixerView()
    {
        var tabs = MixerTabs.Visibility == Visibility.Visible;
        var routing = tabs && RoutingTab.IsChecked == true;
        RoutingPage.Visibility = routing ? Visibility.Visible : Visibility.Collapsed;
        // The chain area stays visible and hides its own parts: collapsing the whole
        // control drops its list from UI Automation (and screen readers) after later layout changes.
        EffectsEditor.View = !tabs ? ChainView.Split : routing ? ChainView.Hidden : EditorTab.IsChecked == true ? ChainView.Editor : ChainView.List;
        EffectsEditor.IsSurfaceActive = SettingsSurface.Visibility != Visibility.Visible && !routing;
    }

    private void OnMixerTabChanged(object sender, RoutedEventArgs e)
    {
        if (_preferencesReady) { UpdateMixerView(); }
    }

    /// <summary>In the narrow layout, shows one mixer view.</summary>
    private void ShowMixerTab(RadioButton tab)
    {
        if (MixerTabs.Visibility == Visibility.Visible && tab.IsChecked != true) { tab.IsChecked = true; }
    }

    private readonly Dictionary<Grid, StackPanel[]> _cardPanels = [];

    /// <summary>
    /// Puts cards into equal columns (each 360 to 600 px wide), filled in
    /// reading order. Each column stacks on its own, so a short card never
    /// leaves a gap waiting for a taller neighbour.
    /// </summary>
    private void LayoutCards(Grid body, double width, params Border[] cards)
    {
        const double min = 360, max = 600, gap = 16;
        width = Math.Max(240, width - body.Padding.Left - body.Padding.Right);
        var columns = (int)Math.Clamp(Math.Floor((width + gap) / (min + gap)), 1, cards.Length);
        var columnWidth = Math.Min(max, (width - gap * (columns - 1)) / columns);
        body.Width = columnWidth * columns + gap * (columns - 1) + body.Padding.Left + body.Padding.Right;
        if (_cardPanels.TryGetValue(body, out var current))
        {
            if (current.Length == columns) { return; }
            // Parent can be null while Settings is collapsed. Clear the known
            // containers before reparenting, including when resized in the mixer.
            foreach (var panel in current) { panel.Children.Clear(); }
        }
        body.Children.Clear(); body.ColumnDefinitions.Clear();
        var panels = new StackPanel[columns];
        for (var c = 0; c < columns; c++)
        {
            body.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            panels[c] = new StackPanel { Spacing = gap };
            Grid.SetColumn(panels[c], c);
            body.Children.Add(panels[c]);
        }
        for (var i = 0; i < cards.Length; i++) { panels[i % columns].Children.Add(cards[i]); }
        _cardPanels[body] = panels;
    }

    private void OnSavePluginPathsClicked(object sender, RoutedEventArgs e)
    {
        _preferences = _preferences with { PluginPaths = PluginPaths.Text };
        SavePreferences(); ShowSettingsResult("Plugin folders saved. Scan to look in them.");
    }

    private async void OnInspectPluginsClicked(object sender, RoutedEventArgs e)
    {
        if (!ScanPluginsButton.IsEnabled) { return; }
        ScanPluginsButton.IsEnabled = false;
        ScanProgress.IsActive = true;
        try
        {
            var roots = new[]
            {
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Programs", "Common", "VST3"),
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "Common Files", "VST3")
            }.Concat(_preferences.PluginPaths.Split('\n', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries));
            var bundles = new List<string>();
            var errors = new List<string>();
            foreach (var root in roots.Distinct(StringComparer.OrdinalIgnoreCase))
            {
                var pending = new Queue<string>(); pending.Enqueue(root);
                while (pending.Count > 0 && bundles.Count < 128)
                {
                    var folder = pending.Dequeue();
                    if (!Directory.Exists(folder)) { continue; }
                    try
                    {
                        foreach (var path in Directory.EnumerateFileSystemEntries(folder))
                        {
                            var attributes = File.GetAttributes(path);
                            if ((attributes & FileAttributes.ReparsePoint) != 0) { continue; }
                            if (Path.GetExtension(path).Equals(".vst3", StringComparison.OrdinalIgnoreCase)) { bundles.Add(path); }
                            else if ((attributes & FileAttributes.Directory) != 0) { pending.Enqueue(path); }
                        }
                    }
                    catch (Exception error) when (error is IOException or UnauthorizedAccessException) { errors.Add(error.Message); }
                }
            }
            var results = new List<string>();
            var problems = new List<string>(errors);
            var catalog = new List<PluginCatalogEntry>();
            foreach (var bundle in bundles.Distinct(StringComparer.OrdinalIgnoreCase))
            {
                PluginStatus.Text = $"Scanning {Path.GetFileName(bundle)} ({results.Count + 1} of {bundles.Count}) in a separate process…";
                var start = new System.Diagnostics.ProcessStartInfo(Path.Combine(AppContext.BaseDirectory, EngineLauncher.EngineFileName))
                { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true };
                start.ArgumentList.Add("--inspect-vst3"); start.ArgumentList.Add(bundle);
                using var process = System.Diagnostics.Process.Start(start) ?? throw new IOException("Plugin inspector could not start.");
                var stdout = process.StandardOutput.ReadToEndAsync();
                var stderr = process.StandardError.ReadToEndAsync();
                using var deadline = CancellationTokenSource.CreateLinkedTokenSource(_lifetime.Token);
                // Shell plugins (Waves) enumerate hundreds of classes; give them time.
                deadline.CancelAfter(TimeSpan.FromSeconds(15));
                try
                {
                    await process.WaitForExitAsync(deadline.Token);
                    var json = await stdout; var error = await stderr;
                    if (process.ExitCode == 0)
                    {
                        using var document = System.Text.Json.JsonDocument.Parse(json);
                        var factory = document.RootElement;
                        var effects = PluginCatalog.Effects(bundle, factory).ToList();
                        catalog.AddRange(effects);
                        results.Add(effects.Count == 0
                            ? $"{Path.GetFileName(bundle)} · {factory.GetProperty("vendor").GetString()}\nNo audio effects (instrument or other plugin type)"
                            : $"{Path.GetFileName(bundle)} · {factory.GetProperty("vendor").GetString()}\n{string.Join(", ", effects.Select(effect => effect.Name).Distinct())}");
                    }
                    else
                    {
                        results.Add(bundle);
                        problems.Add($"{Path.GetFileName(bundle)} — could not be read (exit {process.ExitCode}): {error.Trim()}");
                    }
                }
                catch (OperationCanceledException)
                {
                    if (!process.HasExited) { process.Kill(entireProcessTree: true); }
                    results.Add(bundle);
                    problems.Add($"{Path.GetFileName(bundle)} — took too long to answer and was skipped");
                    if (_lifetime.IsCancellationRequested) { break; }
                }
                _library.SetEntries(catalog);
            }
            PluginCatalog.Save(catalog);
            EffectsEditor.AvailablePlugins = catalog;
            _library.SetEntries(catalog);
            _library.SetProblems(problems);
            PluginStatus.Text = $"Found {catalog.Count} effects in {results.Count} VST3 files. Each plugin is checked in a separate process before it runs in your chain.";
            File.WriteAllLines(ScanProblemsFile, problems);
        }
        catch (Exception error) when (error is IOException or System.ComponentModel.Win32Exception or System.Text.Json.JsonException)
        { PluginStatus.Text = $"Scan failed: {error.Message}"; }
        finally { ScanPluginsButton.IsEnabled = true; ScanProgress.IsActive = false; }
    }
    private async void OnStartClicked(object sender, RoutedEventArgs e) => await RunCommandAsync(async engine =>
    {
        await engine.ConfigureAudioAsync(Configuration(), _lifetime.Token);
        ShowState(await engine.StartAudioAsync(_lifetime.Token), true);
    });
    private async void OnStopClicked(object sender, RoutedEventArgs e) => await RunCommandAsync(async engine =>
        ShowState(await engine.StopAudioAsync(_lifetime.Token), true));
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
        ShowDevices(await engine.ListDevicesAsync(_lifetime.Token)));
    private async void OnReconnectClicked(object sender, RoutedEventArgs e) => await ConnectAsync();
    private async void OnClosed(object sender, WindowEventArgs args)
    {
        _closed = true;
        _tintSaveTimer.Stop();
        if (Root.XamlRoot is { } xr)
        {
            // Resize accepts outer-window pixels; persisting client dimensions
            // would shrink the window by its border on every launch.
            _preferences = _preferences with { Width = AppWindow.Size.Width / xr.RasterizationScale, Height = AppWindow.Size.Height / xr.RasterizationScale };
            SavePreferences();
        }
        EffectsEditor.CloseEditors();
        _appearance.Close();
        await _lifetime.CancelAsync();
        await DisconnectAsync();
    }
}

public sealed record DeviceChoice(string? Id, string Name);
