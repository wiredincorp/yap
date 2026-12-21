using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;

namespace MicChain.App;

/// <summary>
/// The footer: the play/stop, mute and monitor toggles; one pill per target
/// with its menu (the microphone and its channels, the virtual mic, and the
/// output with the stream's numbers and their hover card); the headphone EQ
/// button while it applies; and the user's arrangement of parts. Each action
/// has one home here; the menus only hold what the footer itself does not show.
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

    private void SetUpFooter()
    {
        PlayButton.Resources = TransportColors.Live();
        MuteButton.Resources = TransportColors.Muted();
        MonitorButton.Resources = TransportColors.Monitor();
        PlayButton.ToggleRequested += (_, _) => OnPlayClicked(this, new RoutedEventArgs());
        // Mute and monitor flip at once and apply; the engine's reply confirms them.
        MuteButton.ToggleRequested += (_, _) => { MuteButton.IsChecked = MuteButton.IsChecked != true; OnMuteClicked(this, new RoutedEventArgs()); };
        MonitorButton.ToggleRequested += (_, _) => { MonitorButton.IsChecked = MonitorButton.IsChecked != true; OnMonitorClicked(this, new RoutedEventArgs()); };
        foreach (var toggle in new ToggleButton[] { MuteButton, MonitorButton })
        {
            toggle.Checked += (_, _) => UpdateTransport();
            toggle.Unchecked += (_, _) => UpdateTransport();
        }
        SetUpStatusCard();
        SetUpNotifications();

        void Menu(MenuFlyout menu, Action build, bool afterCable = false)
        {
            menu.Opening += (_, _) => { EffectsEditor.SetOverlayOpen(true); _statusCard!.IsOpen = false; build(); };
            if (afterCable) { menu.Closed += OnCableMenuClosed; }
            else { menu.Closed += (_, _) => EffectsEditor.SetOverlayOpen(false); }
        }
        Menu(MicQuickMenu, BuildMicMenu);
        Menu(VirtualMicQuickMenu, () => BuildVirtualMicMenu(VirtualMicQuickMenu), afterCable: true);
        Menu(StreamQuickMenu, () => BuildStreamMenu(StreamQuickMenu), afterCable: true);
        Menu(CableSwitchMenu, () => BuildVirtualMicMenu(CableSwitchMenu), afterCable: true);
        Menu(MonitorQuickMenu, BuildMonitorMenu);
        Menu(HeadphoneQuickMenu, BuildHeadphoneMenu);
        Menu(FooterContextMenu, BuildFooterMenu);
        // A pill's menu is as wide as the pill at its fullest, at least, so it reads as the pill's own.
        var menuWidth = new Style(typeof(MenuFlyoutPresenter))
        {
            Setters = { new Setter(FrameworkElement.MinWidthProperty, MicPillMaxWidth + 20) },
        };
        MicQuickMenu.MenuFlyoutPresenterStyle = VirtualMicQuickMenu.MenuFlyoutPresenterStyle = StreamQuickMenu.MenuFlyoutPresenterStyle = menuWidth;
        // The output pill names the monitor while the virtual mic carries the output; the mic pill names the input.
        foreach (var combo in new[] { CaptureDevice, RenderDevice, MonitorDevice }) { combo.SelectionChanged += (_, _) => ShowStreamStatus(); }
        MonitorButton.Checked += (_, _) => ShowStreamStatus();
        MonitorButton.Unchecked += (_, _) => ShowStreamStatus();
        UpdateTransport();
        UpdateFooterHeadphones();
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
        SetTip(MonitorButton, monitoring ? $"Monitoring through {ChoiceName(MonitorDevice)}. Click to stop." : "Monitor: hear yourself");
    }

    /// <summary>Sets a string tooltip only when it changes, so one already open stays open.</summary>
    private static void SetTip(FrameworkElement element, string text)
    {
        if (ToolTipService.GetToolTip(element) as string != text) { ToolTipService.SetToolTip(element, text); }
    }

    private static string ChoiceName(ComboBox combo) => (combo.SelectedItem as DeviceChoice)?.Name ?? "Windows default";

    // ---- Stream status and its hover card ---------------------------------

    private ToolTip? _statusCard;
    private readonly TextBlock _cardTitle = TextStyles.Text(string.Empty, TextStyles.BodyStrong);
    private readonly Dictionary<string, (FrameworkElement Row, TextBlock Value)> _cardRows = [];
    private static readonly string[] CardRowNames = ["Virtual mic", "Sample rate", "Latency", "Dropouts", "Input", "Output", "Monitor", "Headphones", "Engine"];

    /// <summary>
    /// The status button's hover card: a title, then labelled rows. It is made
    /// once and its text updated in place; replacing the tooltip on every meter
    /// update is what closed it under the pointer.
    /// </summary>
    private void SetUpStatusCard()
    {
        var body = new StackPanel { Spacing = 8, MinWidth = 240 };
        body.Children.Add(_cardTitle);
        var rows = new StackPanel();
        foreach (var name in CardRowNames)
        {
            var row = new Grid { ColumnSpacing = 12, Margin = new Thickness(0, 2, 0, 2) };
            row.ColumnDefinitions.Add(new() { Width = new GridLength(80) });
            row.ColumnDefinitions.Add(new() { Width = new GridLength(1, GridUnitType.Star) });
            var label = TextStyles.Text(name, TextStyles.SecondaryCaption);
            var value = TextStyles.Text(string.Empty, TextStyles.Caption);
            Grid.SetColumn(value, 1);
            row.Children.Add(label);
            row.Children.Add(value);
            rows.Children.Add(row);
            _cardRows[name] = (row, value);
        }
        body.Children.Add(rows);
        body.Children.Add(TextStyles.Text("Click to choose where you hear yap, or to see where the delay comes from", TextStyles.TertiaryCaption));
        _statusCard = new ToolTip { Content = body, MaxWidth = 400, Placement = PlacementMode.Top };
        ToolTipService.SetToolTip(StreamStatusButton, _statusCard);
    }

    /// <summary>
    /// The footer's three pills: the microphone (device, endpoint and
    /// channels), the virtual mic (the cable, and whether other apps hear
    /// yap, with its dot) and the output (where you hear yap, with the
    /// stream's delay and rate, and its hover card).
    /// </summary>
    private void ShowStreamStatus()
    {
        var connected = _engine is not null;
        var mic = FooterSummary.Microphone(connected, MicrophoneName(), FooterChannelChoice());
        SetLines(MicTitle, MicDetails, mic);
        AutomationProperties.SetName(MicStatusButton, $"{mic.Title}: microphone");
        AutomationProperties.SetItemStatus(MicStatusButton, mic.Details);
        SetTip(MicStatusButton, $"Microphone: {MicrophoneName()}\n{mic.Details}");

        var virtualMic = FooterSummary.VirtualMic(connected, CableCard.Status);
        SetLines(VirtualMicTitle, VirtualMicDetails, virtualMic);
        if (_virtualMicTone != virtualMic.Tone) { _virtualMicTone = virtualMic.Tone; ShowDot(StatusCableDot, virtualMic.Tone); }
        // The name starts with what the button shows, for speech input.
        AutomationProperties.SetName(VirtualMicButton, $"{virtualMic.Title}: virtual microphone");
        AutomationProperties.SetItemStatus(VirtualMicButton, virtualMic.Details);
        SetTip(VirtualMicButton, CableStatusText());

        // While the virtual mic carries yap's output, you hear yourself on the monitor.
        var cableOutput = CableSetup.InUse(CableCard.Cables, CurrentRenderId) is not null;
        var (output, note) = cableOutput
            ? (DeviceOrDefaultName(MonitorDevice), MonitorButton.IsChecked == true ? null : "Monitor off")
            : (_state?.Streams?.Render.DeviceName ?? DeviceOrDefaultName(RenderDevice), (string?)null);
        var line = FooterSummary.Output(connected, output, note, _state?.Status ?? AudioStatus.Stopped, _state?.Streams?.SampleRate, _latencyMs);
        SetLines(StatusCableText, StreamDetails, line);
        AutomationProperties.SetName(StreamStatusButton, $"{line.Title}: output");
        AutomationProperties.SetItemStatus(StreamStatusButton, line.Details);
        UpdateStatusCard();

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

    private FooterTone? _virtualMicTone;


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

        Row("Virtual mic", CableCard.Status switch
        {
            { Working: true, Cable: { } cable } => cable.Name,
            { Stage: CableStage.Routed, Cable: { } cable } => $"{cable.Name}: needs attention",
            { Stage: CableStage.NoCable } => "No cable installed",
            _ => "Off",
        });
        Row("Sample rate", streams is null ? null
            : $"{streams.SampleRate / 1000.0:0.###} kHz" + (streams.Capture.NativeFormat && streams.Render.NativeFormat ? string.Empty : " · converted"));
        Row("Latency", running && _latencyMs is { } total
            ? $"{total:0} ms" + (PluginPresentation.AddedDelayText(_pluginLatencyMs, _effectLatencyMs) is { Length: > 0 } added ? $" · {added}" : string.Empty)
            : null);
        Row("Dropouts", running && _dropouts is { } d
            ? d.Underruns + d.Gaps + d.Dropped == 0 ? "None" : $"{d.Underruns} underruns · {d.Gaps} gaps · {d.Dropped} dropped"
            : null);
        Row("Input", streams?.Capture.DeviceName ?? (connected ? ChoiceName(CaptureDevice) : null));
        Row("Output", streams?.Render.DeviceName ?? (connected ? ChoiceName(RenderDevice) : null));
        Row("Monitor", !connected ? null : MonitorButton.IsChecked == true ? ChoiceName(MonitorDevice) : "Off");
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

    /// <summary>
    /// The output pill's menu: where the delay comes from, then where you hear
    /// yap (the output device, or the monitor while the virtual mic carries
    /// the output), then the microphone or the virtual mic when the user hid
    /// their own pills, then Audio settings. Groups are separated.
    /// </summary>
    private void BuildStreamMenu(MenuFlyout menu)
    {
        var cableOutput = CableSetup.InUse(CableCard.Cables, CurrentRenderId) is not null;
        FillMenu(menu,
        [
            DelayMenuGroup(),
            cableOutput ? MonitorMenuGroup() : OutputMenuGroup(),
            HiddenFromFooter(FooterLayout.VirtualMic) ? CableMenuGroup(menu) : [],
            HiddenFromFooter(FooterLayout.Input) ? InputMenuGroup() : [],
            SettingsMenuGroup(menu),
        ]);
    }

    /// <summary>The virtual mic pill's menu (and the Routing view's pill in narrow windows): off or a cable, then its setup.</summary>
    private void BuildVirtualMicMenu(MenuFlyout menu) => FillMenu(menu, [CableMenuGroup(menu), SettingsMenuGroup(menu, virtualMic: true)]);

    /// <summary>The microphone pill's menu: the input device, then which of its channels are the mic.</summary>
    private void BuildMicMenu()
    {
        var menu = MicQuickMenu;
        var devices = new List<MenuFlyoutItemBase> { MenuHeader("Microphone") };
        devices.AddRange(DeviceItems(CaptureDevice, "MicDeviceMenu", "Microphone"));
        var settings = new MenuFlyoutItem { Text = "Input settings…" };
        settings.Click += (_, _) => FocusAudio(InputChannelsChoice);
        FillMenu(menu, [devices, InputChannelGroup(), [settings]]);
    }

    private static void FillMenu(MenuFlyout menu, IEnumerable<List<MenuFlyoutItemBase>> groups)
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

    /// <summary>While the virtual mic carries the output: the device you hear yourself on.</summary>
    private List<MenuFlyoutItemBase> MonitorMenuGroup()
    {
        var items = new List<MenuFlyoutItemBase> { MenuHeader("Hear yourself through") };
        items.AddRange(DeviceItems(MonitorDevice, "OutputMonitorMenu", "Monitor"));
        return items.Count > 1 ? items : [];
    }

    // ---- Delay breakdown -----------------------------------------------------

    /// <summary>The last breakdown the engine sent, shown at once while a fresh one is asked for.</summary>
    private DelayBreakdown? _delay;
    /// <summary>The delay submenu of the open output menu, while there is one.</summary>
    private MenuFlyoutSubItem? _delayItem;

    private static bool SupportsDelay(EngineConnection? engine) =>
        engine?.Info.Capabilities?.Contains("audio.delay.v1") == true;

    /// <summary>
    /// The footer's delay, taken apart: a submenu first in the output button's menu, while
    /// audio runs on an engine that can say where its delay comes from (DelayList).
    /// </summary>
    private List<MenuFlyoutItemBase> DelayMenuGroup()
    {
        _delayItem = null;
        if (!SupportsDelay(_engine) || _state is not { Status: AudioStatus.Running, Streams: { } streams }) { return []; }
        if (_delay?.SampleRate != streams.SampleRate) { _delay = null; }
        var item = new MenuFlyoutSubItem { Icon = new FontIcon { Glyph = "" } };
        ToolTipService.SetToolTip(item, "Where the delay comes from");
        _delayItem = item;
        FillDelayItem(item, _delay);
        _ = RefreshDelayAsync(item);
        return [item];
    }

    private void FillDelayItem(MenuFlyoutSubItem item, DelayBreakdown? delay)
    {
        item.Items.Clear();
        if (delay is null)
        {
            item.Text = "Delay";
            item.Items.Add(new MenuFlyoutItem { Text = "Measuring…", IsEnabled = false });
            AutomationProperties.SetName(item, "Delay: measuring");
            return;
        }
        item.Text = DelayList.Title(delay);
        AutomationProperties.SetName(item, item.Text);
        // Enabled, so each part's tooltip shows and the keyboard reaches it; a click only closes the menu.
        foreach (var row in DelayList.Rows(delay))
        {
            item.Items.Add(DelayLine(row.Label, row.Value, row.Tip));
        }
        item.Items.Add(new MenuFlyoutSeparator());
        var estimate = DelayList.IsEstimate(delay);
        item.Items.Add(DelayLine("Total", DelayList.Total(delay), estimate
            ? "Part of this is worked out from buffer sizes rather than measured."
            : "Measured with the devices' own timestamps, plus what the plugins report."));
        if (DelayList.NotCounted(delay) is { Length: > 0 } left)
        {
            item.Items.Add(new MenuFlyoutItem { Text = left, IsEnabled = false, FontSize = 12 });
        }

        static MenuFlyoutItem DelayLine(string label, string value, string tip)
        {
            var line = new MenuFlyoutItem { Text = label, KeyboardAcceleratorTextOverride = value };
            ToolTipService.SetToolTip(line, tip);
            AutomationProperties.SetName(line, $"{label}: {value}");
            AutomationProperties.SetHelpText(line, tip);
            return line;
        }
    }

    /// <summary>Asks the engine for a fresh breakdown and shows it, if the menu that asked is still open.</summary>
    private async void ShowDelayDetails()
    {
        if (_engine is not { } engine) { return; }
        try
        {
            var delay = await engine.GetDelayAsync(_lifetime.Token);
            if (_closed || engine != _engine || _state?.Status != AudioStatus.Running) { return; }
            var rows = DelayList.Rows(delay);
            var largest = rows.MaxBy(row => row.Ms);
            var panel = new StackPanel { Spacing = 8, MaxWidth = 320 };
            panel.Children.Add(TextStyles.Text(DelayList.Title(delay), TextStyles.BodyStrong));
            foreach (var row in rows)
            {
                var line = TextStyles.Text($"{row.Label}   {row.Value}", TextStyles.Body);
                ToolTipService.SetToolTip(line, row.Tip);
                panel.Children.Add(line);
            }
            if (largest is not null)
            {
                panel.Children.Add(TextStyles.Text($"Largest contribution · {largest.Label}. {largest.Tip}", TextStyles.SecondaryCaption, wrap: true));
            }
            if (DelayList.NotCounted(delay) is { Length: > 0 } left) { panel.Children.Add(TextStyles.Text(left, TextStyles.SecondaryCaption, wrap: true)); }
            if (delay.Effects.Any(e => e.Ms > 0))
            {
                var listen = new Button { Content = "Adjust monitoring delay" };
                panel.Children.Add(listen);
                listen.Click += (_, _) => FocusAudio(MonitorTapRow);
            }
            var flyout = new Flyout { Content = panel };
            flyout.Opened += (_, _) => EffectsEditor.SetOverlayOpen(true);
            flyout.Closed += (_, _) => EffectsEditor.SetOverlayOpen(false);
            flyout.ShowAt(SearchCommands);
        }
        catch (Exception e) when (e is EngineException or IOException or OperationCanceledException or ObjectDisposedException)
        { if (!_closed) { ShowChainMessage("Delay is unavailable. Check that audio is running."); } }
    }

    private async Task RefreshDelayAsync(MenuFlyoutSubItem item)
    {
        if (_engine is not { } engine) { return; }
        try
        {
            var delay = await engine.GetDelayAsync(_lifetime.Token);
            _delay = delay;
            if (_delayItem == item) { FillDelayItem(item, delay); }
        }
        catch (Exception e) when (e is EngineException or IOException or OperationCanceledException or ObjectDisposedException) { }
    }

    /// <summary>Hides the menu, then runs the action: cable changes show their result in Settings.</summary>
    private void AfterMenuCloses(MenuFlyout menu, Func<Task> action)
    {
        _afterCableMenuCloses = action;
        menu.Hide();
    }

    /// <summary>Virtual microphone: off, or the cable other apps hear yap through.</summary>
    private List<MenuFlyoutItemBase> CableMenuGroup(MenuFlyout menu)
    {
        var items = new List<MenuFlyoutItemBase>();
        var render = CurrentRenderId;
        var cables = CableCard.Cables;
        var inUse = CableSetup.InUse(cables, render);
        var ready = _engine is not null && !CableCard.Busy;
        items.Add(MenuHeader("Virtual microphone"));
        if (cables.Count == 0)
        {
            items.Add(new MenuFlyoutItem { Text = CableCard.Status is null ? "Looking for virtual cables…" : "No virtual cable is installed", IsEnabled = false });
            return items;
        }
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
        return items;
    }

    /// <summary>
    /// The microphone, as submenus. Its pill is its home; it shows in the
    /// output menu only when the user hid that pill from a wide window's footer.
    /// </summary>
    private List<MenuFlyoutItemBase> InputMenuGroup()
    {
        var items = new List<MenuFlyoutItemBase> { DeviceSubmenu("Microphone", CaptureDevice, "QuickInput") };
        AddInputChannelItems(items);
        return items;
    }

    /// <summary>
    /// The output devices yap can play through instead of a virtual cable
    /// (cables are the virtual mic's choices above). One is checked while
    /// the virtual mic is off; choosing one while it is on turns it off.
    /// </summary>
    private List<MenuFlyoutItemBase> OutputMenuGroup()
    {
        var items = new List<MenuFlyoutItemBase> { MenuHeader("Output device") };
        if (RenderDevice.ItemsSource is not IEnumerable<DeviceChoice> devices) { return []; }
        var cables = CableCard.Cables;
        var cable = CableSetup.InUse(cables, CurrentRenderId) ?? CableSetup.InUse(cables, RenderDevice.SelectedValue as string);
        var selectedId = RenderDevice.SelectedValue as string;
        var ready = _engine is not null && !_busy;
        foreach (var choice in FooterSummary.Playback(devices, d => d.Id, cables))
        {
            var id = choice.Id;
            var item = new RadioMenuFlyoutItem { Text = choice.Name, GroupName = "OutputDeviceMenu", IsChecked = cable is null && id == selectedId, IsEnabled = ready };
            AutomationProperties.SetName(item, $"Output: {choice.Name}");
            if (cable is not null) { ToolTipService.SetToolTip(item, $"Play through {choice.Name}. Other apps stop hearing yap."); }
            item.Click += async (_, _) =>
            {
                if (cable is null && id == selectedId) { return; }
                await SelectComboChoiceAsync(RenderDevice, id);
            };
            items.Add(item);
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

    private MenuFlyoutSubItem DeviceSubmenu(string title, ComboBox source, string groupName)
    {
        var sub = new MenuFlyoutSubItem { Text = title, IsEnabled = _engine is not null && !_busy };
        if (source.ItemsSource is IEnumerable<DeviceChoice> devices)
        {
            var selectedId = source.SelectedValue as string;
            foreach (var choice in devices)
            {
                var id = choice.Id;
                var item = new RadioMenuFlyoutItem { Text = choice.Name, GroupName = groupName, IsChecked = id == selectedId };
                item.Click += async (_, _) => await SelectComboChoiceAsync(source, id);
                sub.Items.Add(item);
            }
        }
        return sub;
    }

    /// <summary>The monitor button's chevron: which device you hear yourself through. The button turns it on and off.</summary>
    private void BuildMonitorMenu()
    {
        var menu = MonitorQuickMenu;
        menu.Items.Clear();
        menu.Items.Add(MenuHeader("Hear yourself through"));
        if (MonitorDevice.ItemsSource is not IEnumerable<DeviceChoice> devices) { return; }
        var selectedId = MonitorDevice.SelectedValue as string;
        var ready = _engine is not null && !_busy;
        foreach (var choice in devices)
        {
            var id = choice.Id;
            var item = new RadioMenuFlyoutItem { Text = choice.Name, GroupName = "MonitorDeviceMenu", IsChecked = id == selectedId, IsEnabled = ready };
            item.Click += async (_, _) => await SelectComboChoiceAsync(MonitorDevice, id);
            menu.Items.Add(item);
        }
        if (SupportsMonitorTap(_engine))
        {
            var mode = new MenuFlyoutItem { Text = "Choose mic effects to hear…" };
            mode.Click += (_, _) => FocusAudio(MonitorTapRow);
            menu.Items.Add(new MenuFlyoutSeparator());
            menu.Items.Add(mode);
        }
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
