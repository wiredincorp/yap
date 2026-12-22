using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;

namespace MicChain.App;

/// <summary>
/// The footer: one microphone dropdown (physical inputs, channels and virtual
/// mic setup/status split by divider), a separate headphones dropdown
/// (self-monitoring, monitor device, independent MON listening volume, monitor
/// mode and direct output when virtual mic is off), plain visible latency with
/// hover/focus details, headphone EQ while it applies, and the play/stop and
/// mute transport controls.
/// </summary>
public sealed partial class MainWindow
{
    /// <summary>What a start or stop in flight is doing, for the play button's tooltip.</summary>
    private string? _pendingTransport;
    private string _playTip = string.Empty;
    private double? _latencyMs;
    private double _pluginLatencyMs;
    private double _effectLatencyMs;
    private (ulong Underruns, ulong Gaps, ulong Dropped)? _dropouts;
    private FooterTone? _virtualMicTone;
    private FooterTone? _listeningTone;
    private float? _micMonitorLevel;
    private bool _syncingListening;
    private DispatcherTimer? _listeningVolumeTimer;
    private int _listeningVolumeEdit;
    private double? _listeningVolumePending;

    private void SetUpFooter()
    {
        PlayButton.Resources = TransportColors.Live();
        MuteButton.Resources = TransportColors.Muted();
        MonitorButton.Resources = TransportColors.Live();
        PlayButton.ToggleRequested += (_, _) => OnPlayClicked(this, new RoutedEventArgs());
        // Mute and monitor flip at once and apply; the engine's reply confirms them.
        MuteButton.ToggleRequested += (_, _) => { MuteButton.IsChecked = MuteButton.IsChecked != true; OnMuteClicked(this, new RoutedEventArgs()); };
        MonitorButton.ToggleRequested += (_, _) => { MonitorButton.IsChecked = MonitorButton.IsChecked != true; OnMonitorClicked(this, new RoutedEventArgs()); };
        foreach (var toggle in new ToggleButton[] { MuteButton, MonitorButton })
        {
            toggle.Checked += (_, _) => { UpdateTransport(); ShowStreamStatus(); };
            toggle.Unchecked += (_, _) => { UpdateTransport(); ShowStreamStatus(); };
        }
        SetUpStatusCard();
        SetUpNotifications();
        SetUpListeningFlyout();

        void Menu(MenuFlyout menu, Action build, bool afterCable = false)
        {
            menu.Opening += (_, _) => { EffectsEditor.SetOverlayOpen(true); if (_statusCard is not null) { _statusCard.IsOpen = false; } build(); };
            if (afterCable) { menu.Closed += OnCableMenuClosed; }
            else { menu.Closed += (_, _) => EffectsEditor.SetOverlayOpen(false); }
        }
        Menu(MicQuickMenu, BuildMicMenu, afterCable: true);
        Menu(CableSwitchMenu, () => BuildVirtualMicMenu(CableSwitchMenu), afterCable: true);
        Menu(HeadphoneQuickMenu, BuildHeadphoneMenu);
        Menu(FooterContextMenu, BuildFooterMenu);
        // Keep the microphone menu at least as wide as its footer pill.
        MicQuickMenu.MenuFlyoutPresenterStyle = new Style(typeof(MenuFlyoutPresenter))
        {
            Setters = { new Setter(FrameworkElement.MinWidthProperty, MicPillMaxWidth + 20) },
        };
        foreach (var combo in new[] { CaptureDevice, RenderDevice, MonitorDevice, MonitorTapChoiceBox })
        {
            combo.SelectionChanged += (_, _) => { ShowStreamStatus(); SyncListeningFlyout(); };
        }
        StreamStatusButton.Click += (_, _) => ShowStreamDetailsFlyout();
        StreamStatusButton.PointerEntered += (_, _) => _ = RefreshDelayForCardAsync();
        StreamStatusButton.GotFocus += (_, _) =>
        {
            _ = RefreshDelayForCardAsync();
            if (StreamStatusButton.FocusState == FocusState.Keyboard && _statusCard is not null)
            {
                UpdateStatusCard();
                _statusCard.IsOpen = true;
            }
        };
        StreamStatusButton.LostFocus += (_, _) => { if (_statusCard is not null) { _statusCard.IsOpen = false; } };

        UpdateTransport();
        UpdateFooterHeadphones();
    }

    private void SetUpListeningFlyout()
    {
        _listeningVolumeTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(60) };
        _listeningVolumeTimer.Tick += (_, _) => { _listeningVolumeTimer.Stop(); _ = FlushListeningVolumeAsync(); };

        ListeningFlyout.Opening += (_, _) =>
        {
            EffectsEditor.SetOverlayOpen(true);
            if (_statusCard is not null) { _statusCard.IsOpen = false; }
            SyncListeningFlyout();
            _ = RefreshListeningVolumeAsync();
        };
        ListeningFlyout.Closed += (_, _) =>
        {
            EffectsEditor.SetOverlayOpen(false);
            _ = FlushListeningVolumeAsync();
        };
        MonitorMenuButton.Click += (_, _) => ListeningFlyout.ShowAt(MonitorMenuButton);

        ListeningDevice.SelectionChanged += async (_, _) =>
        {
            if (_syncingListening || _fillingDevices || _showingState || _engine is null || _busy) { return; }
            if (ListeningDevice.SelectedValue is var id && !Equals(id, MonitorDevice.SelectedValue))
            {
                await SelectComboChoiceAsync(MonitorDevice, id as string);
                SyncListeningFlyout();
            }
        };
        ListeningVolume.ValueChanged += (_, e) =>
        {
            ListeningValue.Text = $"{e.NewValue:0}%";
            if (_syncingListening) { return; }
            _listeningVolumePending = e.NewValue;
            _micMonitorLevel = (float)ChannelStrips.MixLevel(e.NewValue);
            ShowStreamStatus();
            _listeningVolumeTimer.Stop();
            _listeningVolumeTimer.Start();
        };
        ListeningVolume.DoubleTapped += (_, _) =>
        {
            if (ListeningVolume.IsEnabled) { ListeningVolume.Value = 100; }
        };
        ListeningTap.SelectionChanged += (_, _) =>
        {
            if (_syncingListening || _fillingDevices || _showingState || ListeningTap.SelectedIndex < 0) { return; }
            if (MonitorTapChoiceBox.SelectedIndex != ListeningTap.SelectedIndex)
            {
                MonitorTapChoiceBox.SelectedIndex = ListeningTap.SelectedIndex;
            }
            UpdateListeningTapNote();
        };
        DirectOutput.SelectionChanged += async (_, _) =>
        {
            if (_syncingListening || _fillingDevices || _showingState || _engine is null || _busy) { return; }
            if (DirectOutput.SelectedValue is var id && !Equals(id, RenderDevice.SelectedValue))
            {
                await SelectComboChoiceAsync(RenderDevice, id as string);
                SyncListeningFlyout();
            }
        };
        ListeningSettings.Click += (_, _) =>
        {
            ListeningFlyout.Hide();
            ShowSettingsTab(AudioTab);
        };
    }

    private static bool SupportsMixes(EngineConnection? engine) =>
        engine?.Info.Capabilities?.Contains(ChannelStrips.MixCapability) == true;

    private void ResetListeningState()
    {
        _listeningVolumeTimer?.Stop();
        _listeningVolumePending = null;
        _listeningVolumeEdit++;
        _micMonitorLevel = null;
        SyncListeningFlyout();
    }

    private async Task RefreshListeningVolumeAsync()
    {
        if (_engine is not { } engine || !SupportsMixes(engine)) { return; }
        var edit = _listeningVolumeEdit;
        try
        {
            var list = await engine.GetChannelsAsync(_lifetime.Token);
            if (_closed || engine != _engine || edit != _listeningVolumeEdit || list.Mic is not { } mic) { return; }
            _micMonitorLevel = mic.Monitor;
            SyncListeningFlyout();
            ShowStreamStatus();
        }
        catch (Exception e) when (e is EngineException or IOException or OperationCanceledException or ObjectDisposedException) { }
    }

    private async Task FlushListeningVolumeAsync()
    {
        _listeningVolumeTimer?.Stop();
        if (_listeningVolumePending is not { } percent) { return; }
        _listeningVolumePending = null;
        if (_engine is not { } engine || !SupportsMixes(engine)) { return; }
        var edit = ++_listeningVolumeEdit;
        try
        {
            // Reuse the mixer's mic MON level; Stream stays null so outgoing mic is unchanged.
            var list = await engine.SetChannelAsync(
                new ChannelPatch(ChannelStrips.MicId, Monitor: ChannelStrips.MixLevel(percent)), _lifetime.Token);
            if (_closed || engine != _engine || edit != _listeningVolumeEdit) { return; }
            if (list.Mic is { } mic) { _micMonitorLevel = mic.Monitor; }
            SyncListeningFlyout();
            ShowStreamStatus();
        }
        catch (EngineException error) { if (!_closed) { ShowChainMessage(error.Message); } }
        catch (Exception e) when (e is IOException or OperationCanceledException or ObjectDisposedException) { }
    }

    private void SyncListeningFlyout()
    {
        if (_syncingListening) { return; }
        _syncingListening = true;
        try
        {
            var connected = _engine is not null;
            var ready = connected && !_busy;

            if (!ReferenceEquals(ListeningDevice.ItemsSource, MonitorDevice.ItemsSource))
            {
                ListeningDevice.ItemsSource = MonitorDevice.ItemsSource;
            }
            if (ListeningDevice.SelectedIndex != MonitorDevice.SelectedIndex)
            {
                ListeningDevice.SelectedIndex = MonitorDevice.SelectedIndex;
            }
            ListeningDevice.IsEnabled = ready;

            var mixes = SupportsMixes(_engine);
            ListeningLevel.Visibility = !connected || mixes ? Visibility.Visible : Visibility.Collapsed;
            ListeningVolume.IsEnabled = connected && mixes;
            if (_listeningVolumePending is null && _listeningVolumeTimer?.IsEnabled != true)
            {
                var percent = _micMonitorLevel is { } level ? ChannelStrips.MixPercent(level) : 100;
                if (Math.Abs(ListeningVolume.Value - percent) >= 1) { ListeningVolume.Value = percent; }
                ListeningValue.Text = $"{ListeningVolume.Value:0}%";
            }

            var tapSupported = SupportsMonitorTap(_engine);
            ListeningTap.Visibility = tapSupported ? Visibility.Visible : Visibility.Collapsed;
            if (tapSupported)
            {
                if (ListeningTap.ItemsSource is null)
                {
                    ListeningTap.ItemsSource = MonitorTapChoice.Choices.Select(choice => choice.Label).ToList();
                }
                var tapIndex = MonitorTapChoiceBox.SelectedIndex >= 0
                    ? MonitorTapChoiceBox.SelectedIndex
                    : MonitorTapChoice.IndexOf(_state?.Settings.MonitorTap ?? MonitorTap.FullChain);
                if (ListeningTap.SelectedIndex != tapIndex) { ListeningTap.SelectedIndex = tapIndex; }
                ListeningTap.IsEnabled = ready;
            }
            UpdateListeningTapNote();

            var cableOutput = CableSetup.InUse(CableCard.Cables, CurrentRenderId) is not null;
            if (!cableOutput && RenderDevice.ItemsSource is IEnumerable<DeviceChoice> renderDevices)
            {
                var playback = FooterSummary.Playback(renderDevices, d => d.Id, CableCard.Cables).ToList();
                var current = DirectOutput.ItemsSource as IReadOnlyList<DeviceChoice>;
                if (current is null || !current.SequenceEqual(playback)) { DirectOutput.ItemsSource = playback; }
                var selectedId = RenderDevice.SelectedValue as string;
                var idx = playback.FindIndex(d => d.Id == selectedId);
                if (DirectOutput.SelectedIndex != idx) { DirectOutput.SelectedIndex = idx; }
                DirectOutput.Visibility = Visibility.Visible;
                DirectOutput.IsEnabled = ready;
            }
            else
            {
                DirectOutput.Visibility = Visibility.Collapsed;
            }
        }
        finally { _syncingListening = false; }
    }

    private void UpdateListeningTapNote()
    {
        if (!SupportsMonitorTap(_engine))
        {
            ListeningNote.Visibility = Visibility.Collapsed;
            return;
        }
        var tap = MonitorTapChoice.At(ListeningTap.SelectedIndex >= 0 ? ListeningTap.SelectedIndex : MonitorTapChoiceBox.SelectedIndex);
        ListeningNote.Text = MonitorTapChoice.Describe(tap, _state?.Settings.Chain, _state?.Plugins, _state?.Streams?.SampleRate);
        ListeningNote.Visibility = Visibility.Visible;
    }

    // ---- Transport -------------------------------------------------------

    /// <summary>One button: start while stopped, stop while audio runs or is trying to.</summary>
    private void OnPlayClicked(object sender, RoutedEventArgs e)
    {
        if (_state?.Settings.Enabled == true) { OnStopClicked(sender, e); }
        else { OnStartClicked(sender, e); }
    }

    /// <summary>
    /// The transport's icons, names and tooltips from the engine's state. The
    /// play button lights up (the accent) while audio runs or reconnects;
    /// its icon is what a click does.
    /// </summary>
    private void UpdateTransport()
    {
        var connected = _engine is not null;
        var wanted = _state?.Settings.Enabled == true;
        var status = _state?.Status ?? AudioStatus.Stopped;
        var live = connected && wanted && status != AudioStatus.Stopped;
        PlayButton.IsChecked = live;
        PlayGlyph.Glyph = wanted ? "" : "";
        var (tip, state) = !connected ? ("Audio engine disconnected", "Disconnected")
            : _pendingTransport is { } pending ? (pending, pending)
            : !wanted ? ("Start audio", "Stopped")
            : status == AudioStatus.Running ? ("Stop audio", "Running")
            : status == AudioStatus.Recovering ? ("Reconnecting audio… Click to stop.", "Reconnecting")
            : _state?.Error is not null ? ("Audio could not start. Click to stop trying.", "Failed")
            : ("Starting audio… Click to stop.", "Starting");
        AutomationProperties.SetName(PlayButton, wanted ? "Stop audio" : "Start audio");
        AutomationProperties.SetItemStatus(PlayButton, state);
        if (tip != _playTip) { _playTip = tip; ToolTipService.SetToolTip(PlayButton, tip); }

        var muted = MuteButton.IsChecked == true;
        MuteGlyph.Glyph = muted ? "" : "";
        SetTip(MuteButton, muted ? "Output muted: click to unmute" : "Mute output");
        var monitoring = MonitorButton.IsChecked == true;
        SetTip(MonitorButton, monitoring ? $"Monitoring through {ChoiceName(MonitorDevice)}. Click to stop." : "Hear yourself in headphones");
        SetTip(MonitorMenuButton, monitoring ? $"Headphones: monitoring through {ChoiceName(MonitorDevice)}" : "Headphones and monitoring");
    }

    /// <summary>Sets a string tooltip only when it changes, so one already open stays open.</summary>
    private static void SetTip(FrameworkElement element, string text)
    {
        if (ToolTipService.GetToolTip(element) as string != text) { ToolTipService.SetToolTip(element, text); }
    }

    private static string ChoiceName(ComboBox combo) => (combo.SelectedItem as DeviceChoice)?.Name ?? "Windows default";

    // ---- Stream status and its hover/focus card ----------------------------

    private ToolTip? _statusCard;
    private readonly TextBlock _cardTitle = TextStyles.Text(string.Empty, TextStyles.BodyStrong);
    private readonly Dictionary<string, (FrameworkElement Row, TextBlock Value)> _cardRows = [];
    private static readonly string[] CardRowNames = ["Latency", "Breakdown", "Sample rate", "Dropouts", "Virtual mic", "Input", "Output", "Monitor", "Headphones", "Engine"];

    /// <summary>
    /// The latency indicator's hover/focus card: a title, then labelled rows.
    /// Made once and updated in place so live meter ticks do not dismiss it.
    /// </summary>
    private void SetUpStatusCard()
    {
        var body = new StackPanel { Spacing = 8, MinWidth = 240 };
        body.Children.Add(_cardTitle);
        var rows = new StackPanel();
        foreach (var name in CardRowNames)
        {
            var row = new Grid { ColumnSpacing = 12, Margin = new Thickness(0, 2, 0, 2) };
            row.ColumnDefinitions.Add(new() { Width = new GridLength(84) });
            row.ColumnDefinitions.Add(new() { Width = new GridLength(1, GridUnitType.Star) });
            var label = TextStyles.Text(name, TextStyles.SecondaryCaption);
            var value = TextStyles.Text(string.Empty, TextStyles.Caption, wrap: name == "Breakdown");
            Grid.SetColumn(value, 1);
            row.Children.Add(label);
            row.Children.Add(value);
            rows.Children.Add(row);
            _cardRows[name] = (row, value);
        }
        body.Children.Add(rows);
        body.Children.Add(TextStyles.Text("Click or press Enter for delay breakdown and audio settings", TextStyles.TertiaryCaption, wrap: true));
        _statusCard = new ToolTip { Content = body, MaxWidth = 400, Placement = PlacementMode.Top };
        ToolTipService.SetToolTip(StreamStatusButton, _statusCard);
    }

    /// <summary>
    /// Updates the footer controls: microphone (input + virtual mic status),
    /// headphones (monitor device, status and MON volume), and visible latency.
    /// </summary>
    private void ShowStreamStatus()
    {
        var connected = _engine is not null;
        var mic = FooterSummary.Microphone(connected, MicrophoneName(), FooterChannelChoice(), CableCard.Status);
        SetLines(MicTitle, MicDetails, mic);
        if (_virtualMicTone != mic.Tone) { _virtualMicTone = mic.Tone; ShowDot(StatusCableDot, mic.Tone); }
        AutomationProperties.SetName(MicStatusButton, $"{mic.Title}: microphone");
        AutomationProperties.SetItemStatus(MicStatusButton, mic.Details);
        SetTip(MicStatusButton, $"Microphone: {MicrophoneName()}\n{CableStatusText()}");

        var cableOutput = CableSetup.InUse(CableCard.Cables, CurrentRenderId) is not null;
        var monitoring = MonitorButton.IsChecked == true;
        var listeningName = cableOutput || monitoring
            ? DeviceOrDefaultName(MonitorDevice)
            : (_state?.Streams?.Render.DeviceName ?? DeviceOrDefaultName(RenderDevice));
        var listening = FooterSummary.Listening(connected, listeningName, monitoring, cableOutput,
            SupportsMixes(_engine) ? _micMonitorLevel : null);
        SetLines(ListeningTitle, ListeningDetails, listening);
        if (_listeningTone != listening.Tone) { _listeningTone = listening.Tone; ShowDot(ListeningDot, listening.Tone); }
        AutomationProperties.SetName(ListeningButton, $"{listening.Title}: headphones");
        AutomationProperties.SetItemStatus(ListeningButton, listening.Details);
        SetTip(ListeningButton, monitoring
            ? $"Headphones: {listeningName}\n{listening.Details}"
            : $"Headphones: {listeningName}\nClick to hear yourself or adjust listening volume");

        var latency = FooterSummary.Latency(connected, _state?.Status ?? AudioStatus.Stopped, _state?.Streams?.SampleRate, _latencyMs);
        SetLines(LatencyValue, LatencyLabel, latency);
        AutomationProperties.SetName(StreamStatusButton, $"{latency.Title}: latency");
        AutomationProperties.SetItemStatus(StreamStatusButton, latency.Title);
        UpdateStatusCard();
        if (ListeningFlyout.IsOpen) { SyncListeningFlyout(); }

        static void SetLines(TextBlock title, TextBlock details, FooterLine line)
        {
            if (title.Text != line.Title) { title.Text = line.Title; }
            if (details.Text != line.Details) { details.Text = line.Details; }
        }
    }

    /// <summary>The input's endpoint name: the open stream's, else the chosen device's, else Windows' default microphone.</summary>
    private string MicrophoneName()
    {
        if (_state?.Streams?.Capture.DeviceName is { Length: > 0 } running) { return running; }
        if (CaptureDevice.SelectedItem is DeviceChoice { Id: { } } chosen) { return chosen.Name; }
        return _devices.Devices.FirstOrDefault(d => d.Flow == DataFlow.Capture && d.IsDefault)?.Name ?? "Windows default";
    }

    /// <summary>An output list's choice by name; "Windows default" is named after the device it is now.</summary>
    private string DeviceOrDefaultName(ComboBox combo)
    {
        if (combo.SelectedItem is DeviceChoice { Id: { } } chosen) { return chosen.Name; }
        return _devices.Devices.FirstOrDefault(d => d.Flow == DataFlow.Render && d.IsDefault)?.Name ?? "Windows default";
    }

    /// <summary>The input channels in use, when the input has more than one and the engine can choose.</summary>
    private InputChannelChoice? FooterChannelChoice()
    {
        if (!SupportsInputChannels(_engine) || _state is not { } state || InputChannelCount() < 2) { return null; }
        var choices = InputChannelChoices.For(InputChannelCount(), state.Settings);
        var index = InputChannelChoices.IndexOf(choices, state.Settings);
        return index >= 0 ? choices[index] : null;
    }

    private void UpdateStatusCard()
    {
        if (_statusCard is null) { return; }
        var connected = _engine is not null;
        var state = _state;
        var streams = state?.Streams;
        var running = connected && state?.Status == AudioStatus.Running;
        _cardTitle.Text = !connected ? "Audio engine disconnected"
            : running ? "Audio running"
            : state?.Status == AudioStatus.Recovering ? "Reconnecting audio…"
            : "Audio stopped";

        Row("Latency", running && _latencyMs is { } total
            ? $"{total:0} ms" + (PluginPresentation.AddedDelayText(_pluginLatencyMs, _effectLatencyMs) is { Length: > 0 } added ? $" · {added}" : string.Empty)
            : null);
        Row("Breakdown", running && _delay is { } breakdown && breakdown.SampleRate == streams?.SampleRate
            ? string.Join(" · ", DelayList.Rows(breakdown).Select(r => $"{r.Label} {r.Value}"))
            : null);
        Row("Sample rate", streams is null ? null
            : $"{streams.SampleRate / 1000.0:0.###} kHz" + (streams.Capture.NativeFormat && streams.Render.NativeFormat ? string.Empty : " · converted"));
        Row("Dropouts", running && _dropouts is { } d
            ? d.Underruns + d.Gaps + d.Dropped == 0 ? "None" : $"{d.Underruns} underruns · {d.Gaps} gaps · {d.Dropped} dropped"
            : null);
        Row("Virtual mic", CableCard.Status switch
        {
            { Working: true, Cable: { } cable } => cable.Name,
            { Stage: CableStage.Routed, Cable: { } cable } => $"{cable.Name}: needs attention",
            { Stage: CableStage.NoCable } => "No cable installed",
            _ => "Off",
        });
        Row("Input", streams?.Capture.DeviceName ?? (connected ? ChoiceName(CaptureDevice) : null));
        Row("Output", streams?.Render.DeviceName ?? (connected ? ChoiceName(RenderDevice) : null));
        Row("Monitor", !connected ? null
            : MonitorButton.IsChecked == true
                ? ChoiceName(MonitorDevice) + (_micMonitorLevel is { } level && SupportsMixes(_engine) ? $" · {ChannelStrips.MixPercent(level):0}%" : string.Empty)
                : "Off");
        Row("Headphones", state?.Settings.Headphones is not { } headphones || !connected ? null
            : state.Headphones?.Status == AudioStatus.Running ? state.Headphones.Streams?.Render.DeviceName ?? "On"
            : state.Headphones?.Status == AudioStatus.Recovering ? "Waiting for routing"
            : headphones.Enabled && state.Headphones?.Error is not null ? "Not working"
            : "Off");
        Row("Engine", !connected ? null : EngineCardText(streams));

        var help = string.Join(", ", CardRowNames.Where(n => _cardRows[n].Row.Visibility == Visibility.Visible).Select(n => $"{n}: {_cardRows[n].Value.Text}"));
        AutomationProperties.SetHelpText(StreamStatusButton, $"{_cardTitle.Text}. {help}");

        void Row(string name, string? value)
        {
            var (row, text) = _cardRows[name];
            row.Visibility = value is null ? Visibility.Collapsed : Visibility.Visible;
            if (value is not null && text.Text != value) { text.Text = value; }
        }
    }

    /// <summary>"Auto · 10 ms periods · ASIO": the preset, the device periods and the driver model.</summary>
    private string EngineCardText(PassthroughInfo? streams)
    {
        var parts = new List<string>();
        if (SupportsEngineOptions(_engine)) { parts.Add(SelectedEnginePreset() == EnginePreset.Custom ? "Custom" : "Auto"); }
        if (streams is { SampleRate: > 0 })
        {
            var capture = streams.Capture.PeriodFrames * 1000.0 / streams.SampleRate;
            var render = streams.Render.PeriodFrames * 1000.0 / streams.SampleRate;
            parts.Add(Math.Abs(capture - render) < 0.05 ? $"{capture:0.#} ms periods" : $"{capture:0.#}/{render:0.#} ms periods");
            if (streams.Capture.AsioDriver is not null) { parts.Add("ASIO"); }
            else if (streams.Capture.Exclusive || streams.Render.Exclusive) { parts.Add("Exclusive"); }
        }
        return parts.Count == 0 ? "Connected" : string.Join(" · ", parts);
    }

    /// <summary>Latency and dropouts from a meter update; the status redraws only when a shown number changes.</summary>
    private void ShowStreamMeters(AudioMeters meters, double totalMs, double pluginMs, double effectMs)
    {
        double? latency = Math.Round(totalMs);
        var plugins = Math.Round(pluginMs, 1);
        var effects = Math.Round(effectMs, 1);
        (ulong, ulong, ulong)? dropouts = (meters.Underruns, meters.CaptureGlitches, meters.DroppedFrames);
        if (latency == _latencyMs && plugins == _pluginLatencyMs && effects == _effectLatencyMs && dropouts == _dropouts) { return; }
        _latencyMs = latency;
        _pluginLatencyMs = plugins;
        _effectLatencyMs = effects;
        _dropouts = dropouts;
        ShowStreamStatus();
    }

    // ---- Menus -------------------------------------------------------------

    /// <summary>The narrow Routing view's virtual mic menu: off or a cable, then its setup.</summary>
    private void BuildVirtualMicMenu(MenuFlyout menu) => FillMenu(menu, [CableMenuGroup(menu), SettingsMenuGroup(menu, virtualMic: true)]);

    /// <summary>
    /// The microphone dropdown: physical inputs and input channels, separated by
    /// a divider from virtual microphone status, cable selection and setup.
    /// </summary>
    private void BuildMicMenu()
    {
        var menu = MicQuickMenu;
        var devices = new List<MenuFlyoutItemBase> { MenuHeader("Microphone") };
        devices.AddRange(DeviceItems(CaptureDevice, "MicDeviceMenu", "Microphone"));
        var settings = new MenuFlyoutItem { Text = "Input settings…" };
        settings.Click += (_, _) => FocusAudio(InputChannelsChoice);
        FillMenu(menu, [devices, InputChannelGroup(), CableMenuGroup(menu, includeStatusAndSetup: true), [settings]]);
    }

    private static void FillMenu(MenuFlyout menu, List<MenuFlyoutItemBase>[] groups)
    {
        menu.Items.Clear();
        foreach (var group in groups.Where(g => g.Count > 0))
        {
            if (menu.Items.Count > 0) { menu.Items.Add(new MenuFlyoutSeparator()); }
            foreach (var item in group) { menu.Items.Add(item); }
        }
    }

    /// <summary>The input channel choices, in the menu itself: they belong to the microphone.</summary>
    private List<MenuFlyoutItemBase> InputChannelGroup()
    {
        if (!SupportsInputChannels(_engine) || _state is not { } state) { return []; }
        if (InputChannelCount() < 2)
        {
            var single = new MenuFlyoutItem { Text = "One channel, in both ears", IsEnabled = false };
            ToolTipService.SetToolTip(single, "This input has a single channel, so it is already heard on both sides.");
            return [MenuHeader("Input channels"), single];
        }
        var items = new List<MenuFlyoutItemBase> { MenuHeader("Input channels") };
        var choices = InputChannelChoices.For(InputChannelCount(), state.Settings);
        var current = InputChannelChoices.IndexOf(choices, state.Settings);
        for (var i = 0; i < choices.Count; i++)
        {
            var choice = choices[i];
            var item = new RadioMenuFlyoutItem { Text = choice.Label, GroupName = "MicChannelsMenu", IsChecked = i == current, IsEnabled = _engine is not null && !_busy };
            ToolTipService.SetToolTip(item, "Which inputs are your microphone. Mono puts one input in both ears.");
            item.Click += async (_, _) => await ApplyInputChannelsAsync(choice);
            items.Add(item);
        }
        return items;
    }

    /// <summary>One radio item per device of a device list, the chosen one checked.</summary>
    private List<MenuFlyoutItemBase> DeviceItems(ComboBox source, string groupName, string role)
    {
        var items = new List<MenuFlyoutItemBase>();
        if (source.ItemsSource is not IEnumerable<DeviceChoice> devices) { return items; }
        var selectedId = source.SelectedValue as string;
        var ready = _engine is not null && !_busy;
        foreach (var choice in devices)
        {
            var id = choice.Id;
            var item = new RadioMenuFlyoutItem { Text = choice.Name, GroupName = groupName, IsChecked = id == selectedId, IsEnabled = ready };
            AutomationProperties.SetName(item, $"{role}: {choice.Name}");
            item.Click += async (_, _) => { if (id != selectedId) { await SelectComboChoiceAsync(source, id); } };
            items.Add(item);
        }
        return items;
    }

    // ---- Delay breakdown and status flyout ---------------------------------

    /// <summary>The last breakdown the engine sent, for the hover/focus card and click flyout.</summary>
    private DelayBreakdown? _delay;

    private static bool SupportsDelay(EngineConnection? engine) =>
        engine?.Info.Capabilities?.Contains("audio.delay.v1") == true;

    private async Task RefreshDelayForCardAsync()
    {
        if (_engine is not { } engine || !SupportsDelay(engine) || _state?.Status != AudioStatus.Running) { return; }
        try
        {
            var delay = await engine.GetDelayAsync(_lifetime.Token);
            if (_closed || engine != _engine || _state?.Status != AudioStatus.Running) { return; }
            _delay = delay;
            UpdateStatusCard();
        }
        catch (Exception e) when (e is EngineException or IOException or OperationCanceledException or ObjectDisposedException) { }
    }

    /// <summary>Command palette entry point for delay details.</summary>
    private void ShowDelayDetails() => ShowDelayDetailsAt(SearchCommands);

    /// <summary>Latency click handler: interactive delay breakdown while running, else stream status.</summary>
    private void ShowStreamDetailsFlyout()
    {
        if (_statusCard is not null) { _statusCard.IsOpen = false; }
        if (_state?.Status == AudioStatus.Running && SupportsDelay(_engine))
        {
            ShowDelayDetailsAt(StreamStatusButton);
            return;
        }
        UpdateStatusCard();
        var panel = new StackPanel { Spacing = 8, MaxWidth = 320 };
        panel.Children.Add(TextStyles.Text(_cardTitle.Text, TextStyles.BodyStrong));
        foreach (var name in CardRowNames)
        {
            var (row, value) = _cardRows[name];
            if (row.Visibility != Visibility.Visible) { continue; }
            var line = new Grid { ColumnSpacing = 12 };
            line.ColumnDefinitions.Add(new() { Width = new GridLength(84) });
            line.ColumnDefinitions.Add(new() { Width = new GridLength(1, GridUnitType.Star) });
            line.Children.Add(TextStyles.Text(name, TextStyles.SecondaryCaption));
            var text = TextStyles.Text(value.Text, TextStyles.Caption, wrap: true);
            Grid.SetColumn(text, 1);
            line.Children.Add(text);
            panel.Children.Add(line);
        }
        var settings = new Button { Content = "Audio settings", HorizontalAlignment = HorizontalAlignment.Stretch, Height = 34, CornerRadius = new(8), BorderThickness = new(0) };
        panel.Children.Add(settings);
        var flyout = new Flyout { Content = panel, Placement = FlyoutPlacementMode.Top };
        settings.Click += (_, _) => { flyout.Hide(); ShowSettingsTab(AudioTab); };
        flyout.Opened += (_, _) => EffectsEditor.SetOverlayOpen(true);
        flyout.Closed += (_, _) => EffectsEditor.SetOverlayOpen(false);
        flyout.ShowAt(StreamStatusButton);
    }

    /// <summary>Asks the engine for a fresh breakdown and shows it anchored to <paramref name="anchor"/>.</summary>
    private async void ShowDelayDetailsAt(FrameworkElement anchor)
    {
        if (_engine is not { } engine) { return; }
        try
        {
            var delay = await engine.GetDelayAsync(_lifetime.Token);
            if (_closed || engine != _engine || _state?.Status != AudioStatus.Running) { return; }
            _delay = delay;
            UpdateStatusCard();
            var rows = DelayList.Rows(delay);
            var largest = rows.MaxBy(row => row.Ms);
            var panel = new StackPanel { Spacing = 8, MaxWidth = 320 };
            panel.Children.Add(TextStyles.Text(DelayList.Title(delay), TextStyles.BodyStrong));
            foreach (var row in rows)
            {
                var line = new Grid { ColumnSpacing = 12 };
                line.ColumnDefinitions.Add(new() { Width = new GridLength(1, GridUnitType.Star) });
                line.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
                line.Children.Add(TextStyles.Text(row.Label, TextStyles.Body));
                var val = TextStyles.Text(row.Value, TextStyles.Body);
                Grid.SetColumn(val, 1);
                line.Children.Add(val);
                ToolTipService.SetToolTip(line, row.Tip);
                panel.Children.Add(line);
            }
            if (largest is not null)
            {
                panel.Children.Add(TextStyles.Text($"Largest contribution · {largest.Label}. {largest.Tip}", TextStyles.SecondaryCaption, wrap: true));
            }
            if (DelayList.NotCounted(delay) is { Length: > 0 } left) { panel.Children.Add(TextStyles.Text(left, TextStyles.SecondaryCaption, wrap: true)); }
            var flyout = new Flyout { Content = panel, Placement = anchor == StreamStatusButton ? FlyoutPlacementMode.Top : FlyoutPlacementMode.Bottom };
            if (delay.Effects.Any(e => e.Ms > 0))
            {
                var listen = new Button { Content = "Adjust monitoring delay", HorizontalAlignment = HorizontalAlignment.Stretch, Height = 34, CornerRadius = new(8), BorderThickness = new(0) };
                panel.Children.Add(listen);
                listen.Click += (_, _) => { flyout.Hide(); FocusAudio(MonitorTapRow); };
            }
            var audioSettings = new Button { Content = "Audio settings", HorizontalAlignment = HorizontalAlignment.Stretch, Height = 34, CornerRadius = new(8), BorderThickness = new(0) };
            panel.Children.Add(audioSettings);
            audioSettings.Click += (_, _) => { flyout.Hide(); ShowSettingsTab(AudioTab); };
            flyout.Opened += (_, _) => EffectsEditor.SetOverlayOpen(true);
            flyout.Closed += (_, _) => EffectsEditor.SetOverlayOpen(false);
            flyout.ShowAt(anchor);
        }
        catch (Exception e) when (e is EngineException or IOException or OperationCanceledException or ObjectDisposedException)
        { if (!_closed) { ShowChainMessage("Delay is unavailable. Check that audio is running."); } }
    }

    /// <summary>Hides the menu, then runs the action: cable changes show their result in Settings.</summary>
    private void AfterMenuCloses(MenuFlyout menu, Func<Task> action)
    {
        _afterCableMenuCloses = action;
        menu.Hide();
    }

    /// <summary>Virtual microphone: status, off or cable choices, and optional setup shortcut.</summary>
    private List<MenuFlyoutItemBase> CableMenuGroup(MenuFlyout menu, bool includeStatusAndSetup = false)
    {
        var items = new List<MenuFlyoutItemBase>();
        var render = CurrentRenderId;
        var cables = CableCard.Cables;
        var status = CableCard.Status;
        var inUse = CableSetup.InUse(cables, render);
        var ready = _engine is not null && !CableCard.Busy;
        items.Add(MenuHeader("Virtual microphone"));
        if (includeStatusAndSetup && status is { Stage: CableStage.Routed, Cable: { } routed })
        {
            var statusItem = new MenuFlyoutItem
            {
                Text = status.Working ? $"Ready · Select {routed.Recording.Name} in apps" : $"Needs attention · {routed.Name}",
                IsEnabled = false,
                FontSize = 12,
            };
            ToolTipService.SetToolTip(statusItem, CableStatusText());
            items.Add(statusItem);
        }
        if (cables.Count == 0)
        {
            items.Add(new MenuFlyoutItem { Text = status is null ? "Looking for virtual cables…" : "No virtual cable installed", IsEnabled = false });
        }
        else
        {
            var off = new RadioMenuFlyoutItem { Text = "Off", GroupName = "VirtualCable", IsChecked = inUse is null, IsEnabled = ready };
            ToolTipService.SetToolTip(off, inUse is null ? "Other apps don't hear yap" : $"Play through {DeviceName(_cableRouting.OutputAfterCable)} instead");
            AutomationProperties.SetName(off, "Virtual microphone off");
            off.Click += (_, _) => { if (inUse is not null) { AfterMenuCloses(menu, StopCableAsync); } };
            items.Add(off);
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
                item.Click += (_, _) => AfterMenuCloses(menu, () => SwitchCableAsync(cable));
                items.Add(item);
            }
        }
        if (includeStatusAndSetup)
        {
            var setupText = cables.Count == 0 && status is not null ? "Set up virtual mic…"
                : status is { Working: false, Stage: CableStage.Routed } ? "Fix virtual mic…"
                : "Virtual mic setup…";
            var setup = new MenuFlyoutItem { Text = setupText };
            setup.Click += (_, _) => AfterMenuCloses(menu, () => { ShowCableSettings(); return Task.CompletedTask; });
            items.Add(setup);
        }
        return items;
    }

    /// <summary>One way into Settings: the virtual mic's setup when it needs it, Audio settings otherwise.</summary>
    private List<MenuFlyoutItemBase> SettingsMenuGroup(MenuFlyout menu, bool virtualMic = false)
    {
        var status = CableCard.Status;
        var (text, cable) = CableCard.Cables.Count == 0 && status is not null ? ("Set up a virtual mic…", true)
            : status is { Working: false, Stage: CableStage.Routed } ? ("Fix the virtual mic…", true)
            : virtualMic ? ("Virtual mic settings…", true)
            : ("Audio settings…", false);
        var item = new MenuFlyoutItem { Text = text };
        item.Click += (_, _) => AfterMenuCloses(menu, () =>
        {
            if (cable) { ShowCableSettings(); }
            else { ShowSettingsTab(AudioTab); }
            return Task.CompletedTask;
        });
        return [item];
    }

    /// <summary>Whether a wide window's footer would show this part but the user hid it.</summary>
    private bool HiddenFromFooter(string id) =>
        _layoutMode is { Tabs: false } && FooterLayout.Hidden(_preferences.FooterHidden).Contains(id);

    private static MenuFlyoutItem MenuHeader(string text)
    {
        var header = new MenuFlyoutItem { Text = text, IsEnabled = false, FontSize = 12 };
        AutomationProperties.SetHeadingLevel(header, Microsoft.UI.Xaml.Automation.Peers.AutomationHeadingLevel.Level1);
        return header;
    }

    // ---- Headphone EQ ------------------------------------------------------

    /// <summary>Whether the footer has headphone EQ now; set as the footer is laid out.</summary>
    private bool _footerHeadphones;

    /// <summary>
    /// Headphone EQ has a place in the footer on its page and, in wide
    /// windows, wherever it is on: what you hear is then part of what yap does.
    /// </summary>
    private bool HeadphonesInFooter(bool tabs) =>
        _state?.Settings.Headphones is { } settings && (_page == MixerPage.Headphones || (!tabs && settings.Enabled));

    private HeadphoneGuidance FooterHeadphoneGuidance() =>
        HeadphoneGuide.Evaluate(_engine is not null, _state?.Settings.Headphones, _state?.Headphones, _devices);

    /// <summary>The headphone EQ button's lines and dot, and the footer around it when it comes or goes.</summary>
    private void UpdateFooterHeadphones()
    {
        var guidance = FooterHeadphoneGuidance();
        var line = FooterSummary.Headphones(guidance);
        if (HeadphoneTitle.Text != line.Title) { HeadphoneTitle.Text = line.Title; }
        if (HeadphoneRouteText.Text != line.Details) { HeadphoneRouteText.Text = line.Details; }
        ShowDot(HeadphoneDot, line.Tone);
        SetTip(HeadphoneStatusButton, guidance.Route is { } route ? $"{route}\n{guidance.Message}" : guidance.Message);
        AutomationProperties.SetName(HeadphoneStatusButton, line.Title);
        AutomationProperties.SetItemStatus(HeadphoneStatusButton, line.Details);
        AutomationProperties.SetHelpText(HeadphoneStatusButton, guidance.Message);
        if (_layoutMode is { } mode && HeadphonesInFooter(mode.Tabs) != _footerHeadphones)
        {
            ApplyFooterLayout();
            _deviceWidth = -1;
            AdaptLayout();
        }
    }

    /// <summary>
    /// The headphone EQ button's menu: on or off, the fix the Headphones card
    /// offers, where the sound comes from and the headphones, and the full
    /// device form (volume, moving the Windows output) on the page.
    /// </summary>
    private void BuildHeadphoneMenu()
    {
        var menu = HeadphoneQuickMenu;
        menu.Items.Clear();
        var guidance = FooterHeadphoneGuidance();
        var ready = _engine is not null && !_busy;
        if (_state?.Settings.Headphones is not { } settings)
        {
            menu.Items.Add(new MenuFlyoutItem { Text = guidance.Message, IsEnabled = false });
            return;
        }
        if (settings is { SourceDeviceId: { } source, OutputDeviceId: { } output })
        {
            var on = new ToggleMenuFlyoutItem { Text = "Headphone EQ", IsChecked = settings.Enabled, IsEnabled = ready };
            ToolTipService.SetToolTip(on, settings.Enabled ? "Turn headphone EQ off: your headphones play as usual" : "Run what you hear through the headphone chain");
            on.Click += (_, _) => ConfigureHeadphones(new(!settings.Enabled, source, output, settings.GainDb));
            menu.Items.Add(on);
            if (guidance is { Action: HeadphoneAction.RouteWindows or HeadphoneAction.PlayOnHeadphones, ActionLabel: { } label })
            {
                var fix = new MenuFlyoutItem { Text = label, IsEnabled = ready };
                ToolTipService.SetToolTip(fix, guidance.Message);
                var action = guidance.Action;
                fix.Click += (_, _) => _ = RunHeadphoneActionAsync(action);
                menu.Items.Add(fix);
            }
            menu.Items.Add(new MenuFlyoutSeparator());
            var microphoneOutput = CurrentRenderId;
            var cables = HeadphoneGuide.Cables(_devices);
            var renders = _devices.Devices.Where(d => d.Flow == DataFlow.Render).ToList();
            menu.Items.Add(HeadphoneDevices("Sound from", "HeadphoneSourceMenu", cables, source, settings.SourceDeviceName,
                id => HeadphoneGuide.Problem(id, output, microphoneOutput),
                id => new(settings.Enabled, id, output, settings.GainDb)));
            menu.Items.Add(HeadphoneDevices("Headphones", "HeadphoneOutputMenu", renders.Where(d => !cables.Contains(d)).ToList(), output, settings.OutputDeviceName,
                id => HeadphoneGuide.Problem(source, id, microphoneOutput),
                id => new(settings.Enabled, source, id, settings.GainDb)));
            menu.Items.Add(new MenuFlyoutSeparator());
        }
        var setUp = guidance.Stage == HeadphoneStage.NotSetUp;
        var form = new MenuFlyoutItem { Text = setUp ? "Set up headphone EQ…" : "Devices and volume…", IsEnabled = ready };
        form.Click += (_, _) => ShowHeadphoneDevices();
        menu.Items.Add(form);
        if (_page != MixerPage.Headphones)
        {
            var page = new MenuFlyoutItem { Text = "Edit headphone chain", KeyboardAcceleratorTextOverride = "Ctrl+4" };
            page.Click += (_, _) => ShowPage(MixerPage.Headphones);
            menu.Items.Add(page);
        }
    }

    /// <summary>
    /// One of headphone EQ's devices as a submenu. A choice that cannot work
    /// (the same device twice, or the cable your mic plays to) is greyed out
    /// with the reason.
    /// </summary>
    private MenuFlyoutSubItem HeadphoneDevices(string title, string group, IReadOnlyList<AudioDevice> devices, string current, string? savedName,
        Func<string, string?> problem, Func<string, HeadphoneConfiguration> configuration)
    {
        var sub = new MenuFlyoutSubItem { Text = title, IsEnabled = _engine is not null && !_busy };
        var choices = devices.OrderBy(d => d.Name).Select(d => (d.Id, d.Name)).ToList();
        if (!choices.Any(c => string.Equals(c.Id, current, StringComparison.OrdinalIgnoreCase)))
        {
            choices.Insert(0, (current, AudioNotices.Unavailable(savedName)));
        }
        foreach (var (id, name) in choices)
        {
            var chosen = string.Equals(id, current, StringComparison.OrdinalIgnoreCase);
            var why = chosen ? null : problem(id);
            var item = new RadioMenuFlyoutItem { Text = name, GroupName = group, IsChecked = chosen, IsEnabled = why is null };
            if (why is not null) { ToolTipService.SetToolTip(item, why); }
            item.Click += (_, _) => { if (!chosen) { ConfigureHeadphones(configuration(id)); } };
            sub.Items.Add(item);
        }
        return sub;
    }

    /// <summary>The Headphones page with its device form open.</summary>
    private void ShowHeadphoneDevices()
    {
        ShowPage(MixerPage.Headphones);
        ShowMixerTab(EffectsTab);
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () => _headphoneView?.OpenDevices());
    }

    /// <summary>The footer's right-click menu: arranging the footer itself.</summary>
    private void BuildFooterMenu()
    {
        var menu = FooterContextMenu;
        menu.Items.Clear();
        var customize = new MenuFlyoutItem { Text = "Customize footer…", Icon = new FontIcon { Glyph = "" } };
        customize.Click += (_, _) => OpenFooterCustomizer();
        menu.Items.Add(customize);
        var reset = new MenuFlyoutItem
        {
            Text = "Reset footer", Icon = new FontIcon { Glyph = "" },
            IsEnabled = !FooterLayout.IsDefault(_preferences.FooterOrder, _preferences.FooterHidden),
        };
        reset.Click += (_, _) => SetFooter(FooterLayout.Default, []);
        menu.Items.Add(reset);
    }
}
