using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;

namespace MicChain.App;

/// <summary>
/// The footer: the play/stop, mute and monitor toggles, the stream status
/// button with its hover card and menu, and the user's arrangement of parts.
/// Each action has one home here; the menus only hold what the footer itself
/// does not show.
/// </summary>
public sealed partial class MainWindow
{
    /// <summary>What a start or stop in flight is doing, for the play button's tooltip.</summary>
    private string? _pendingTransport;
    private string _playTip = string.Empty;
    private double? _latencyMs;
    private double _pluginLatencyMs;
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

        void Menu(MenuFlyout menu, Action build, bool afterCable = false)
        {
            menu.Opening += (_, _) => { EffectsEditor.SetOverlayOpen(true); _statusCard!.IsOpen = false; build(); };
            if (afterCable) { menu.Closed += OnCableMenuClosed; }
            else { menu.Closed += (_, _) => EffectsEditor.SetOverlayOpen(false); }
        }
        Menu(StreamQuickMenu, () => BuildStreamMenu(StreamQuickMenu), afterCable: true);
        Menu(CableSwitchMenu, () => BuildStreamMenu(CableSwitchMenu), afterCable: true);
        Menu(MonitorQuickMenu, BuildMonitorMenu);
        Menu(FooterContextMenu, BuildFooterMenu);
        // The status menu is as wide as its button, at least, so it reads as the button's own.
        StreamQuickMenu.MenuFlyoutPresenterStyle = new Style(typeof(MenuFlyoutPresenter))
        {
            Setters = { new Setter(FrameworkElement.MinWidthProperty, StatusFullWidth + 20) },
        };
        UpdateTransport();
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
        body.Children.Add(TextStyles.Text("Click to choose the virtual mic", TextStyles.TertiaryCaption));
        _statusCard = new ToolTip { Content = body, MaxWidth = 400, Placement = PlacementMode.Top };
        ToolTipService.SetToolTip(StreamStatusButton, _statusCard);
    }

    /// <summary>
    /// The status button's two lines (the virtual mic, then the stream's rate
    /// and delay) and its hover card.
    /// </summary>
    private void ShowStreamStatus()
    {
        var running = _state?.Status == AudioStatus.Running;
        var streams = _state?.Streams;
        StreamDetails.Text = _engine is null ? "Engine disconnected"
            : running && streams is not null ? (_latencyMs is { } ms ? $"{Rate(streams)}  ·  {ms:0} ms" : Rate(streams))
            : _state?.Status == AudioStatus.Recovering ? "Reconnecting…"
            : "Audio stopped";
        UpdateStatusCard();
    }

    private static string Rate(PassthroughInfo streams) => $"{streams.SampleRate / 1000.0:0.#} kHz";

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
            ? $"{total:0} ms" + (_pluginLatencyMs > 0 ? $" · {_pluginLatencyMs:0.#} ms from plugins" : string.Empty)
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
    private void ShowStreamMeters(AudioMeters meters, double totalMs, double pluginMs)
    {
        double? latency = Math.Round(totalMs);
        var plugins = Math.Round(pluginMs, 1);
        (ulong, ulong, ulong)? dropouts = (meters.Underruns, meters.CaptureGlitches, meters.DroppedFrames);
        if (latency == _latencyMs && plugins == _pluginLatencyMs && dropouts == _dropouts) { return; }
        _latencyMs = latency;
        _pluginLatencyMs = plugins;
        _dropouts = dropouts;
        ShowStreamStatus();
    }

    // ---- Menus -------------------------------------------------------------

    /// <summary>
    /// The status button's menu (and the Routing view's virtual mic pill on
    /// narrow windows): one group per job, separated. It holds only what the
    /// footer does not: the footer's own buttons and pickers are not repeated
    /// here, unless the user hid them from the footer.
    /// </summary>
    private void BuildStreamMenu(MenuFlyout menu)
    {
        menu.Items.Clear();
        List<MenuFlyoutItemBase>[] groups =
        [
            CableMenuGroup(menu),
            InputMenuGroup(),
            OutputMenuGroup(),
            SettingsMenuGroup(menu),
        ];
        foreach (var group in groups.Where(g => g.Count > 0))
        {
            if (menu.Items.Count > 0) { menu.Items.Add(new MenuFlyoutSeparator()); }
            foreach (var item in group) { menu.Items.Add(item); }
        }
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
    /// The input. The footer's picker is its home; it shows here only when
    /// the user hid that picker from a wide window's footer.
    /// </summary>
    private List<MenuFlyoutItemBase> InputMenuGroup()
    {
        var items = new List<MenuFlyoutItemBase>();
        if (HiddenFromFooter(FooterLayout.Input)) { items.Add(DeviceSubmenu("Input device", CaptureDevice, "QuickInput")); }
        // Input channels (MainWindow.Channels.cs) add their submenu to this group.
        return items;
    }

    /// <summary>The output, when the user hid its picker from a wide window's footer.</summary>
    private List<MenuFlyoutItemBase> OutputMenuGroup()
    {
        var items = new List<MenuFlyoutItemBase>();
        if (HiddenFromFooter(FooterLayout.Output)) { items.Add(DeviceSubmenu("Output device", RenderDevice, "QuickOutput")); }
        return items;
    }

    /// <summary>One way into Settings: the virtual mic's setup when it needs it, Audio settings otherwise.</summary>
    private List<MenuFlyoutItemBase> SettingsMenuGroup(MenuFlyout menu)
    {
        var status = CableCard.Status;
        var (text, cable) = CableCard.Cables.Count == 0 && status is not null ? ("Set up a virtual mic…", true)
            : status is { Working: false, Stage: CableStage.Routed } ? ("Fix the virtual mic…", true)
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
