using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Media;

namespace MicChain.App;

/// <summary>
/// The Channels page: a strip for each sound yap mixes into the mic. The soundboard, each group
/// of apps and the second input have a level, a mute, a meter and their own chain of built-in
/// effects, edited here with the same chain editor as the Mic page. The mic and what you hear
/// head the list as links to their own pages. With engines that have two mixes, the mic and
/// each channel also have a level in the stream and in what you hear (the monitor).
/// Polls while it shows, like App audio.
/// </summary>
internal sealed class ChannelsView : UserControl
{
    private readonly IMixerHost _host;
    private readonly Action<MixerPage> _choose;
    private readonly Action<double> _setSoundboardVolume;
    private readonly Grid _listPage = new() { RowSpacing = 12, Padding = new(0, 12, 0, 0) };
    private readonly ContentControl _editorHost = new() { HorizontalContentAlignment = HorizontalAlignment.Stretch, VerticalContentAlignment = VerticalAlignment.Stretch, IsTabStop = false, Visibility = Visibility.Collapsed };
    private readonly StackPanel _rows = new() { Spacing = 4 };
    private readonly TextBlock _note = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly Button _addGroup = new() { Height = 32, CornerRadius = new(8), Content = MixerPages.Label("", "Add app group") };
    private readonly DispatcherTimer _poll = new() { Interval = TimeSpan.FromMilliseconds(1500) };
    private readonly DispatcherTimer _meters = new() { Interval = TimeSpan.FromMilliseconds(100) };
    private readonly Dictionary<string, Strip> _strips = [];
    private readonly Dictionary<string, DispatcherTimer> _levelSends = [];
    private readonly TextBlock _micStatus = TextStyles.Text("", TextStyles.SecondaryCaption);
    private readonly TextBlock _hearStatus = TextStyles.Text("", TextStyles.SecondaryCaption);
    private IReadOnlyList<ChannelInfo> _channels = [];
    private MicMix? _mic;
    private MixSlider? _micStream, _micMonitor;
    private FrameworkElement? _micMixes;
    private IReadOnlyList<AppAudioInfo> _apps = [];
    private DeviceList _devices = new([]);
    private AudioState? _state;
    private bool _audioRunning, _active, _busy, _metering, _showing;
    private string _shown = "\0";

    // The chain editors: one for app groups and the soundboard, one for the second input,
    // which may also have noise suppression. Made when first needed.
    private ChainEditor? _channelEditor, _voiceEditor;
    private readonly Dictionary<ChainEditor, TextBlock> _editorTitles = [];
    private readonly Dictionary<ChainEditor, TextBlock> _editorNotes = [];
    private string? _editing;
    private ChainConfig? _draft;
    private bool _dirty, _sendingChain;

    private sealed class Strip
    {
        public required Grid Root;
        public required TextBlock Name;
        public required TextBlock Status;
        public required Slider Gain;
        public required TextBlock GainText;
        public required Border Level;
        public required Border Track;
        public required ToggleButton Mute;
        public required FontIcon MuteGlyph;
        public required Button Effects;
        public required TextBlock EffectsText;
        public ToggleSwitch? Enabled;
        public ComboBox? Device;
        public ComboBox? Buffer;
        public FrameworkElement? Settings;
        public required MixSlider Stream;
        public required MixSlider Monitor;
        public required FrameworkElement Mixes;
        public required ChannelInfo Channel;
    }

    /// <summary>A level in one mix: a slider and its percentage, sent once the slider rests.</summary>
    private sealed class MixSlider
    {
        public required Slider Slider;
        public required TextBlock Text;
        public required DispatcherTimer Send;
        public required FrameworkElement Root;
    }

    private sealed record DeviceChoice(string Id, string Name);

    public ChannelsView(IMixerHost host, Action<MixerPage> choose, Action<double> setSoundboardVolume)
    {
        _host = host;
        _choose = choose;
        _setSoundboardVolume = setSoundboardVolume;
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        VerticalContentAlignment = VerticalAlignment.Stretch;
        ToolTipService.SetToolTip(_addGroup, "Put some apps in a channel of their own, such as music or a game, with its own level and effects");
        AutomationProperties.SetAutomationId(_addGroup, "AddAppGroup");
        _addGroup.Flyout = NameFlyout("New app group", "Add", "Music", async name => await RunAsync(engine => engine.AddChannelGroupAsync(name, _host.Lifetime), $"Added {name}. Pick it for an app on App audio."));
        var header = MixerPages.Header(MixerPages.Switcher(MixerPage.Channels, choose), _addGroup);
        var intro = TextStyles.Text("Each sound yap mixes into your mic has its own level, mute, meter and effects. Effects on a channel run on it alone, before its level. Stream is how much of it other apps hear in your mic; You hear is how much of it is in your monitor.", TextStyles.SecondaryCaption, wrap: true);
        var body = new StackPanel { Spacing = 12 };
        body.Children.Add(intro);
        body.Children.Add(_note);
        body.Children.Add(_rows);
        var scroll = new ScrollViewer { Content = body, HorizontalScrollMode = ScrollMode.Disabled, VerticalScrollBarVisibility = ScrollBarVisibility.Auto, Padding = new(0, 0, 4, 0) };
        var card = TextStyles.Card(scroll);
        _listPage.RowDefinitions.Add(new() { Height = GridLength.Auto });
        _listPage.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        _listPage.Children.Add(header);
        _listPage.Children.Add(card); Grid.SetRow(card, 1);
        Content = new Grid { Children = { _listPage, _editorHost } };
        _poll.Tick += async (_, _) => await RefreshAsync();
        _meters.Tick += async (_, _) => await PollMetersAsync();
        Unloaded += (_, _) => { _poll.Stop(); _meters.Stop(); };
        Render();
    }

    /// <summary>Polls while the page shows, so meters move and new apps appear in groups.</summary>
    public bool Active
    {
        get => _active;
        set
        {
            if (_active == value) { return; }
            _active = value;
            if (value) { _ = RefreshAsync(); _poll.Start(); _meters.Start(); }
            else { _poll.Stop(); _meters.Stop(); }
        }
    }

    /// <summary>The chain editors made so far, for the window to style and size.</summary>
    public IEnumerable<ChainEditor> Editors => new[] { _channelEditor, _voiceEditor }.OfType<ChainEditor>();

    /// <summary>The editor showing a channel's chain, or null while the list shows.</summary>
    public ChainEditor? ShownEditor => _editing is null ? null : _editorHost.Content as ChainEditor;

    /// <summary>Lays out the editors as the window's chain view says; hidden ones stop their work.</summary>
    public void SetEditorView(ChainView view, bool active)
    {
        foreach (var editor in Editors)
        {
            var open = ReferenceEquals(editor, ShownEditor);
            editor.View = open ? view : ChainView.Hidden;
            editor.IsSurfaceActive = open && active;
        }
    }

    /// <summary>A new state: the Mic and What you hear strips and the second input's device list.</summary>
    public void ShowState(AudioState? state)
    {
        _state = state;
        _micStatus.Text = ChannelStrips.MicStatus(state, _mic);
        _hearStatus.Text = ChannelStrips.HearStatus(state);
        if (_strips.TryGetValue("input2", out var input)) { FillDevices(input); }
    }

    public void ShowDevices(DeviceList devices)
    {
        _devices = devices;
        if (_strips.TryGetValue("input2", out var input)) { FillDevices(input); }
    }

    /// <summary>The engine went away or came back.</summary>
    public void EngineChanged()
    {
        if (_editing is not null) { CloseEditor(); }
        _shown = "\0";
        _channels = [];
        Render();
        if (_active) { _ = RefreshAsync(); }
    }

    private bool Supported => _host.Engine?.Info.Capabilities?.Contains(ChannelStrips.Capability) == true;

    private bool MixesSupported => _host.Engine?.Info.Capabilities?.Contains(ChannelStrips.MixCapability) == true;

    private async Task RefreshAsync()
    {
        if (_busy || _host.Engine is not { } engine) { if (_host.Engine is null) { Render(); } return; }
        if (!Supported) { Render(); return; }
        _busy = true;
        try
        {
            var list = await engine.GetChannelsAsync(_host.Lifetime);
            if (engine.Info.Capabilities?.Contains("apps.audio.v1") == true) { _apps = await engine.GetAppsAsync(_host.Lifetime); }
            Show(list);
        }
        catch (Exception e) when (e is EngineException or IOException or OperationCanceledException or ObjectDisposedException) { }
        finally { _busy = false; }
    }

    private async Task PollMetersAsync()
    {
        if (_metering || _host.Engine is not { } engine || !Supported || _editing is not null) { return; }
        _metering = true;
        try
        {
            var levels = await engine.GetChannelLevelsAsync(_host.Lifetime);
            foreach (var (id, peak) in levels)
            {
                if (_strips.TryGetValue(id, out var strip)) { strip.Level.Width = strip.Channel.Enabled == false ? 0 : ChannelStrips.MeterFraction(peak) * 48; }
            }
        }
        catch (Exception e) when (e is EngineException or IOException or OperationCanceledException or ObjectDisposedException) { }
        finally { _metering = false; }
    }

    private void Show(ChannelList list)
    {
        _channels = list.Channels;
        _mic = list.Mic;
        _audioRunning = list.Running;
        Render();
    }

    private void Render()
    {
        string? problem = _host.Engine is null ? "Connect to the audio engine to change channels."
            : !Supported ? "This audio engine has no channels. Quit yap from the tray and open it again to update it." : null;
        _note.Text = problem ?? string.Empty;
        _note.Visibility = problem is null ? Visibility.Collapsed : Visibility.Visible;
        _addGroup.IsEnabled = problem is null && _channels.Count(c => c.Kind == ChannelKind.Apps) < 5;
        var key = problem is null ? string.Join('|', _channels.Select(c => $"{c.Id}:{c.Name}")) : problem;
        if (key != _shown)
        {
            _shown = key;
            _strips.Clear();
            _rows.Children.Clear();
            _micStream = NewMixSlider("Stream", "Mic in the stream", ChannelStrips.MixTip(null, monitor: false), level => SetAsync(new(ChannelStrips.MicId, Stream: level)));
            _micMonitor = NewMixSlider("You hear", "Mic in what you hear", ChannelStrips.MixTip(null, monitor: true), level => SetAsync(new(ChannelStrips.MicId, Monitor: level)));
            _rows.Children.Add(LinkRow(MixerPages.Glyph(MixerPage.Effects), "Mic", _micStatus, "Mic effects", "Your voice and its effects, with plugins", MixerPage.Effects, _micMixes = MixRow(_micStream, _micMonitor)));
            foreach (var channel in problem is null ? _channels : [])
            {
                var strip = BuildStrip(channel);
                _strips[channel.Id] = strip;
                _rows.Children.Add(strip.Root);
            }
            _rows.Children.Add(LinkRow(MixerPages.Glyph(MixerPage.Headphones), "What you hear", _hearStatus, "Effects on what you hear", "Everything Windows plays, through its own chain, on your headphones", MixerPage.Headphones));
        }
        foreach (var channel in _channels)
        {
            if (_strips.TryGetValue(channel.Id, out var strip)) { Update(strip, channel); }
        }
        if (_micStream is { } micStream && _micMonitor is { } micMonitor && _micMixes is { } micMixes)
        {
            var mixes = problem is null && MixesSupported && _mic is not null;
            micMixes.Visibility = mixes ? Visibility.Visible : Visibility.Collapsed;
            if (_mic is { } mic) { ShowMix(micStream, mic.Stream); ShowMix(micMonitor, mic.Monitor); }
        }
        _micStatus.Text = ChannelStrips.MicStatus(_state, _mic);
        _hearStatus.Text = ChannelStrips.HearStatus(_state);
    }

    /// <summary>The mic or what you hear: a strip that opens its own page, with an optional row under it.</summary>
    private Grid LinkRow(string glyph, string name, TextBlock status, string action, string tip, MixerPage page, FrameworkElement? below = null)
    {
        var grid = RowGrid();
        if (below is not null)
        {
            grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
            grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
            grid.Children.Add(below); Grid.SetRow(below, 1); Grid.SetColumn(below, 1); Grid.SetColumnSpan(below, 5);
        }
        grid.Children.Add(Icon(glyph));
        status.TextTrimming = TextTrimming.CharacterEllipsis;
        var text = new StackPanel { Spacing = 0, VerticalAlignment = VerticalAlignment.Center, Children = { TextStyles.Text(name, TextStyles.BodyStrong), status } };
        ToolTipService.SetToolTip(text, tip);
        grid.Children.Add(text); Grid.SetColumn(text, 1);
        var open = new Button { Content = MixerPages.Label("", "Effects"), VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(open, action);
        ToolTipService.SetToolTip(open, $"Open {action.ToLowerInvariant()}");
        open.Click += (_, _) => _choose(page);
        grid.Children.Add(open); Grid.SetColumn(open, 4);
        return grid;
    }

    private static Grid RowGrid()
    {
        var grid = new Grid { ColumnSpacing = 12, RowSpacing = 6, Padding = new(8), CornerRadius = new(10) };
        foreach (var width in new[] { GridLength.Auto, new GridLength(1, GridUnitType.Star), GridLength.Auto, GridLength.Auto, GridLength.Auto, GridLength.Auto })
        {
            grid.ColumnDefinitions.Add(new() { Width = width });
        }
        return grid;
    }

    private static Grid Icon(string glyph)
    {
        var icon = new Grid { Width = 32, Height = 32, VerticalAlignment = VerticalAlignment.Center };
        icon.Children.Add(new FontIcon { Glyph = glyph, FontSize = 20, Style = TextStyles.Get("EffectIconStyle") });
        return icon;
    }

    private Strip BuildStrip(ChannelInfo channel)
    {
        var grid = RowGrid();
        grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        grid.Children.Add(Icon(ChannelStrips.Glyph(channel.Kind)));
        var name = TextStyles.Text(channel.Name, TextStyles.BodyStrong);
        var status = TextStyles.Text("", TextStyles.SecondaryCaption);
        status.TextTrimming = TextTrimming.CharacterEllipsis;
        var text = new StackPanel { Spacing = 0, VerticalAlignment = VerticalAlignment.Center, Children = { name, status } };
        grid.Children.Add(text); Grid.SetColumn(text, 1);

        var muteGlyph = new FontIcon { Glyph = "", FontSize = 16 };
        var mute = new ToggleButton { Content = muteGlyph, Width = 40, Height = 32, Padding = new(0), VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(mute, $"Mute {channel.Name}");
        grid.Children.Add(mute); Grid.SetColumn(mute, 3);
        var effectsText = new TextBlock { Text = "Effects", VerticalAlignment = VerticalAlignment.Center };
        var effects = new Button
        {
            VerticalAlignment = VerticalAlignment.Center,
            Content = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, Children = { new FontIcon { Glyph = "", FontSize = 14 }, effectsText } },
        };
        AutomationProperties.SetName(effects, $"Effects on {channel.Name}");
        grid.Children.Add(effects); Grid.SetColumn(effects, 4);

        // The level, its percentage and the meter, under the name.
        var gain = new Slider { Minimum = 0, Maximum = ChannelStrips.MaxPercent, StepFrequency = 1, SmallChange = 5, LargeChange = 10, IsThumbToolTipEnabled = false, VerticalAlignment = VerticalAlignment.Center, MaxWidth = 320 };
        AutomationProperties.SetName(gain, $"{channel.Name} level");
        ToolTipService.SetToolTip(gain, "Its level, before the mixes. Double-click for 100%.");
        var gainText = TextStyles.Text("100%", TextStyles.SecondaryCaption);
        gainText.Width = 36;
        gainText.TextAlignment = TextAlignment.Right;
        gainText.VerticalAlignment = VerticalAlignment.Center;
        var level = new Border
        {
            Height = 4, CornerRadius = new(2), HorizontalAlignment = HorizontalAlignment.Left,
            Background = (Brush)Application.Current.Resources["AccentFillColorDefaultBrush"], Width = 0,
        };
        var track = new Border
        {
            Width = 48, Height = 4, CornerRadius = new(2), VerticalAlignment = VerticalAlignment.Center,
            Background = (Brush)Application.Current.Resources["SegmentTrackBrush"], Child = level,
        };
        ToolTipService.SetToolTip(track, "Its level after effects, level and mute");
        var levelRow = new Grid { ColumnSpacing = 12 };
        levelRow.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        levelRow.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        levelRow.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        levelRow.Children.Add(gain);
        levelRow.Children.Add(gainText); Grid.SetColumn(gainText, 1);
        levelRow.Children.Add(track); Grid.SetColumn(track, 2);
        grid.Children.Add(levelRow); Grid.SetRow(levelRow, 1); Grid.SetColumn(levelRow, 1); Grid.SetColumnSpan(levelRow, 5);

        // Its level in each mix, under its own level.
        Strip? built = null;
        var stream = NewMixSlider("Stream", $"{channel.Name} in the stream", ChannelStrips.MixTip(channel.Kind, monitor: false),
            level => SetAsync(new(built!.Channel.Id, Stream: level)));
        var monitor = NewMixSlider("You hear", $"{channel.Name} in what you hear", ChannelStrips.MixTip(channel.Kind, monitor: true),
            level => SetAsync(new(built!.Channel.Id, Monitor: level)));
        var mixes = MixRow(stream, monitor);
        grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        grid.Children.Add(mixes); Grid.SetRow(mixes, 2); Grid.SetColumn(mixes, 1); Grid.SetColumnSpan(mixes, 5);

        var strip = new Strip
        {
            Root = grid, Name = name, Status = status, Gain = gain, GainText = gainText, Level = level, Track = track,
            Mute = mute, MuteGlyph = muteGlyph, Effects = effects, EffectsText = effectsText, Channel = channel,
            Stream = stream, Monitor = monitor, Mixes = mixes,
        };
        built = strip;
        mute.Click += async (_, _) => await SetAsync(new(strip.Channel.Id, Muted: mute.IsChecked == true));
        effects.Click += (_, _) => OpenEditor(strip.Channel);
        gain.ValueChanged += (_, e) =>
        {
            gainText.Text = $"{e.NewValue:0}%";
            if (_showing) { return; }
            // Sent once the slider rests, not on every step.
            if (!_levelSends.TryGetValue(strip.Channel.Id, out var timer))
            {
                timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(150) };
                timer.Tick += async (_, _) => { timer.Stop(); await SendLevelAsync(strip); };
                _levelSends[strip.Channel.Id] = timer;
            }
            timer.Stop(); timer.Start();
        };
        gain.DoubleTapped += (_, _) => gain.Value = 100;

        switch (channel.Kind)
        {
            case ChannelKind.Apps:
                var menu = GroupMenu(strip);
                grid.Children.Add(menu); Grid.SetColumn(menu, 5);
                break;
            case ChannelKind.Input:
                AddInputControls(strip, grid);
                break;
        }
        return strip;
    }

    /// <summary>An app group's menu: rename it, or remove it (its apps go back to App audio).</summary>
    private Button GroupMenu(Strip strip)
    {
        var more = new Button { Content = new FontIcon { Glyph = "", FontSize = 14 }, Width = 32, Height = 32, Padding = new(0), Style = TextStyles.Get("QuietButtonStyle"), VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(more, $"More for {strip.Channel.Name}");
        ToolTipService.SetToolTip(more, "Rename or remove");
        var menu = new MenuFlyout();
        var rename = new MenuFlyoutItem { Text = "Rename…", Icon = new FontIcon { Glyph = "" } };
        rename.Click += (_, _) =>
        {
            var flyout = NameFlyout("Rename group", "Rename", strip.Channel.Name, async name => await SetAsync(new(strip.Channel.Id, Name: name)));
            flyout.ShowAt(more);
        };
        menu.Items.Add(rename);
        var remove = new MenuFlyoutItem { Text = "Remove group", Icon = new FontIcon { Glyph = "" } };
        remove.Click += async (_, _) => await RunAsync(engine => engine.RemoveChannelGroupAsync(strip.Channel.Id, _host.Lifetime),
            $"Removed {strip.Channel.Name}. Its apps are back in App audio.");
        menu.Items.Add(remove);
        more.Flyout = menu;
        // The default group stays; it has no menu.
        more.Visibility = strip.Channel.Id == "apps" ? Visibility.Collapsed : Visibility.Visible;
        return more;
    }

    /// <summary>The second input: its switch, and under the level its device and buffer.</summary>
    private void AddInputControls(Strip strip, Grid grid)
    {
        var enabled = new ToggleSwitch { OnContent = null, OffContent = null, MinWidth = 0, Width = 40, VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(enabled, "Mix in a second input");
        AutomationProperties.SetAutomationId(enabled, "SecondInputEnabled");
        enabled.Toggled += async (_, _) =>
        {
            if (_showing || enabled.IsOn == (strip.Channel.Enabled == true)) { return; }
            await SetAsync(new(strip.Channel.Id, Enabled: enabled.IsOn));
        };
        grid.Children.Add(enabled); Grid.SetColumn(enabled, 5);
        strip.Enabled = enabled;

        var device = new ComboBox { Header = "Input", PlaceholderText = "Choose an input", HorizontalAlignment = HorizontalAlignment.Stretch, DisplayMemberPath = nameof(DeviceChoice.Name), MinWidth = 160 };
        AutomationProperties.SetAutomationId(device, "SecondInputDevice");
        ToolTipService.SetToolTip(device, "A second microphone, an instrument or another recording device. Windows turns it to stereo at your mic's rate.");
        device.SelectionChanged += async (_, _) =>
        {
            if (_showing || device.SelectedItem is not DeviceChoice choice || choice.Id == strip.Channel.DeviceId) { return; }
            await SetAsync(new(strip.Channel.Id, DeviceId: choice.Id, DeviceName: choice.Name));
        };
        var buffer = new ComboBox { Header = "Buffer", HorizontalAlignment = HorizontalAlignment.Stretch, ItemsSource = ChannelStrips.Buffers.Select(b => b.Label).ToList(), MinWidth = 160 };
        AutomationProperties.SetAutomationId(buffer, "SecondInputBuffer");
        ToolTipService.SetToolTip(buffer, "How long its sound waits before it plays. Shorter is heard sooner; longer rides out its clock drifting from your mic's. Steady is the safe default.");
        buffer.SelectionChanged += async (_, _) =>
        {
            if (_showing || buffer.SelectedIndex < 0) { return; }
            var choice = ChannelStrips.Buffers[buffer.SelectedIndex];
            ToolTipService.SetToolTip(buffer, choice.Tip);
            if (choice.Buffer == strip.Channel.Buffer) { return; }
            await SetAsync(new(strip.Channel.Id, Buffer: choice.Buffer));
        };
        var settings = new Grid { ColumnSpacing = 12 };
        settings.ColumnDefinitions.Add(new() { Width = new(2, GridUnitType.Star) });
        settings.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        settings.Children.Add(device);
        settings.Children.Add(buffer); Grid.SetColumn(buffer, 1);
        grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        grid.Children.Add(settings); Grid.SetRow(settings, 3); Grid.SetColumn(settings, 1); Grid.SetColumnSpan(settings, 5);
        (strip.Device, strip.Buffer, strip.Settings) = (device, buffer, settings);
        FillDevices(strip);
    }

    /// <summary>The recording devices, the mic's marked; a saved device that is gone stays listed.</summary>
    private void FillDevices(Strip strip)
    {
        if (strip.Device is not { } combo) { return; }
        var mic = _state?.Streams?.Capture.DeviceId ?? _state?.Settings.CaptureDeviceId;
        var choices = _devices.Devices.Where(d => d.Flow == DataFlow.Capture).OrderBy(d => d.Name)
            .Select(d => new DeviceChoice(d.Id, string.Equals(d.Id, mic, StringComparison.OrdinalIgnoreCase) ? $"{d.Name} (your mic)" : d.Name)).ToList();
        if (strip.Channel.DeviceId is { Length: > 0 } saved && choices.All(c => c.Id != saved))
        {
            choices.Add(new(saved, AudioNotices.Unavailable(strip.Channel.DeviceName)));
        }
        var key = string.Join('|', choices.Select(c => c.Id + c.Name));
        _showing = true;
        try
        {
            if (combo.Tag as string != key) { combo.Tag = key; combo.ItemsSource = choices; }
            combo.SelectedItem = choices.FirstOrDefault(c => c.Id == strip.Channel.DeviceId);
        }
        finally { _showing = false; }
    }

    private void Update(Strip strip, ChannelInfo channel)
    {
        strip.Channel = channel;
        _showing = true;
        try
        {
            var percent = ChannelStrips.Percent(channel.Level);
            if (strip.Gain.FocusState == FocusState.Unfocused && Math.Abs(strip.Gain.Value - percent) >= 1 && _levelSends.GetValueOrDefault(channel.Id)?.IsEnabled != true) { strip.Gain.Value = percent; }
            strip.Mute.IsChecked = channel.Muted;
            if (strip.Enabled is { } enabled && enabled.IsOn != (channel.Enabled == true)) { enabled.IsOn = channel.Enabled == true; }
            if (strip.Buffer is { } buffer)
            {
                var index = ChannelStrips.Buffers.ToList().FindIndex(b => b.Buffer == (channel.Buffer ?? InputBuffer.Steady));
                if (buffer.SelectedIndex != index) { buffer.SelectedIndex = index; }
                ToolTipService.SetToolTip(buffer, ChannelStrips.Buffers[Math.Max(index, 0)].Tip);
            }
        }
        finally { _showing = false; }
        var (stream, monitor) = ChannelStrips.Mix(channel);
        ShowMix(strip.Stream, stream);
        ShowMix(strip.Monitor, monitor);
        strip.Mixes.Visibility = MixesSupported && channel.Stream is not null ? Visibility.Visible : Visibility.Collapsed;
        FillDevices(strip);
        strip.GainText.Text = $"{strip.Gain.Value:0}%";
        strip.Name.Text = channel.Name;
        strip.Status.Text = ChannelStrips.Status(channel, _apps, _audioRunning);
        ToolTipService.SetToolTip(strip.Status, strip.Status.Text);
        strip.MuteGlyph.Glyph = channel.Muted ? "" : "";
        ToolTipService.SetToolTip(strip.Mute, channel.Muted ? $"{channel.Name} is muted: click to unmute" : $"Mute {channel.Name}");
        var count = ChannelStrips.ActiveEffects(channel.Chain);
        strip.EffectsText.Text = count == 0 ? "Effects" : $"Effects · {count}";
        ToolTipService.SetToolTip(strip.Effects, ChannelStrips.Effects(channel.Chain));
        var on = channel.Enabled != false;
        strip.Gain.IsEnabled = strip.Mute.IsEnabled = strip.Effects.IsEnabled = strip.Stream.Slider.IsEnabled = strip.Monitor.Slider.IsEnabled = on;
        if (strip.Settings is { } settings) { settings.Visibility = on ? Visibility.Visible : Visibility.Collapsed; }
        strip.Root.Opacity = on ? 1 : 0.75;
        if (!on) { strip.Level.Width = 0; }
    }

    private async Task SendLevelAsync(Strip strip)
    {
        var level = ChannelStrips.Level(strip.Gain.Value);
        // The soundboard's level is its volume, which the soundboard keeps and sends.
        if (strip.Channel.Kind == ChannelKind.Soundboard) { _setSoundboardVolume(level); return; }
        await SetAsync(new(strip.Channel.Id, Level: level));
    }

    private Task SetAsync(ChannelPatch patch) => RunAsync(engine => engine.SetChannelAsync(patch, _host.Lifetime), null);

    /// <summary>A labelled slider for one mix level, 0 to 100 %; <paramref name="send"/> gets the level once it rests.</summary>
    private MixSlider NewMixSlider(string label, string name, string tip, Func<double, Task> send)
    {
        var slider = new Slider { Minimum = 0, Maximum = 100, StepFrequency = 1, SmallChange = 5, LargeChange = 10, IsThumbToolTipEnabled = false, VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(slider, name);
        ToolTipService.SetToolTip(slider, tip);
        var caption = TextStyles.Text(label, TextStyles.SecondaryCaption);
        caption.VerticalAlignment = VerticalAlignment.Center;
        var text = TextStyles.Text("100%", TextStyles.SecondaryCaption);
        text.Width = 36;
        text.TextAlignment = TextAlignment.Right;
        text.VerticalAlignment = VerticalAlignment.Center;
        var root = new Grid { ColumnSpacing = 8 };
        root.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        root.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        root.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        root.Children.Add(caption);
        root.Children.Add(slider); Grid.SetColumn(slider, 1);
        root.Children.Add(text); Grid.SetColumn(text, 2);
        var timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(150) };
        timer.Tick += async (_, _) => { timer.Stop(); await send(ChannelStrips.MixLevel(slider.Value)); };
        slider.ValueChanged += (_, e) =>
        {
            text.Text = $"{e.NewValue:0}%";
            if (_showing) { return; }
            // Sent once the slider rests, not on every step.
            timer.Stop(); timer.Start();
        };
        slider.DoubleTapped += (_, _) => slider.Value = 100;
        return new MixSlider { Slider = slider, Text = text, Send = timer, Root = root };
    }

    /// <summary>The Stream and You hear sliders side by side.</summary>
    private static Grid MixRow(MixSlider stream, MixSlider monitor)
    {
        var row = new Grid { ColumnSpacing = 16, MaxWidth = 560, HorizontalAlignment = HorizontalAlignment.Left };
        row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        row.Children.Add(stream.Root);
        row.Children.Add(monitor.Root); Grid.SetColumn(monitor.Root, 1);
        return row;
    }

    /// <summary>Shows a mix level, unless the user is moving its slider or a change waits to be sent.</summary>
    private void ShowMix(MixSlider mix, float level)
    {
        var percent = ChannelStrips.MixPercent(level);
        if (mix.Slider.FocusState == FocusState.Unfocused && !mix.Send.IsEnabled && Math.Abs(mix.Slider.Value - percent) >= 1)
        {
            _showing = true;
            try { mix.Slider.Value = percent; }
            finally { _showing = false; }
        }
        mix.Text.Text = $"{mix.Slider.Value:0}%";
    }

    private async Task RunAsync(Func<EngineConnection, Task<ChannelList>> send, string? done)
    {
        if (_host.Engine is not { } engine) { return; }
        try
        {
            Show(await send(engine));
            if (done is not null) { _host.ShowMessage(done); }
        }
        catch (EngineException error) { _host.ShowMessage(error.Message); await RefreshAsync(); }
        catch (Exception e) when (e is IOException or OperationCanceledException or ObjectDisposedException) { }
    }

    /// <summary>A small form that asks for a name, for adding or renaming a group.</summary>
    private static Flyout NameFlyout(string title, string action, string initial, Func<string, Task> done)
    {
        var flyout = new Flyout { Placement = FlyoutPlacementMode.BottomEdgeAlignedRight };
        var box = new TextBox { Header = "Name", MaxLength = 40, Width = 240, PlaceholderText = initial };
        var go = new Button { Content = action, Style = TextStyles.Get("AccentButtonStyle"), HorizontalAlignment = HorizontalAlignment.Right };
        async Task Submit()
        {
            if (ChannelStrips.GroupName(box.Text) is not { } name) { return; }
            flyout.Hide();
            await done(name);
        }
        go.Click += async (_, _) => await Submit();
        box.KeyDown += async (_, e) => { if (e.Key == Windows.System.VirtualKey.Enter) { e.Handled = true; await Submit(); } };
        box.TextChanged += (_, _) => go.IsEnabled = ChannelStrips.GroupName(box.Text) is not null;
        flyout.Opening += (_, _) => { box.Text = action == "Add" ? string.Empty : initial; go.IsEnabled = ChannelStrips.GroupName(box.Text) is not null; };
        flyout.Opened += (_, _) => box.Focus(FocusState.Programmatic);
        flyout.Content = new StackPanel { Spacing = 12, Children = { TextStyles.Text(title, TextStyles.BodyStrong), box, go } };
        return flyout;
    }

    // ---- A channel's chain ------------------------------------------------------------

    /// <summary>Set by the window: the layout to give a chain editor as it opens.</summary>
    public Action<ChainEditor>? EditorCreated { get; set; }

    /// <summary>Set by the window: a chain editor opened or closed, so its view is laid out again.</summary>
    public Action? EditorChanged { get; set; }

    private ChainEditor EditorFor(ChannelKind kind)
    {
        var voice = kind == ChannelKind.Input;
        if ((voice ? _voiceEditor : _channelEditor) is { } existing) { return existing; }
        var editor = new ChainEditor(voice ? ChainTarget.Voice : ChainTarget.Channel);
        var back = new Button { Style = TextStyles.Get("QuietButtonStyle"), Padding = new(8, 2, 8, 4), Margin = new(-8, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center };
        var title = TextStyles.Text("", TextStyles.Subtitle);
        title.VerticalAlignment = VerticalAlignment.Center;
        back.Content = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, Children = { new FontIcon { Glyph = "", FontSize = 16, VerticalAlignment = VerticalAlignment.Center }, title } };
        AutomationProperties.SetAutomationId(back, "ChannelEffectsBack");
        ToolTipService.SetToolTip(back, "Back to Channels");
        back.Click += (_, _) => CloseEditor();
        editor.TitleSlot.Content = back;
        var note = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
        var card = TextStyles.Card(note);
        card.Padding = new(12, 10, 12, 12);
        editor.SidebarPresets.Children.Add(card);
        editor.DraftEdited += (_, chain) => { _draft = chain; _dirty = true; };
        editor.EditDebounced += async (_, _) => await SendChainAsync();
        editor.Message += (_, text) => _host.ShowMessage(text);
        _editorTitles[editor] = title;
        _editorNotes[editor] = note;
        if (voice) { _voiceEditor = editor; } else { _channelEditor = editor; }
        EditorCreated?.Invoke(editor);
        return editor;
    }

    private void OpenEditor(ChannelInfo channel)
    {
        var editor = EditorFor(channel.Kind);
        _editing = channel.Id;
        _draft = channel.Chain;
        _dirty = false;
        _editorTitles[editor].Text = channel.Name;
        AutomationProperties.SetName((Button)editor.TitleSlot.Content, $"{channel.Name} effects. Back to Channels");
        _editorNotes[editor].Text = channel.Kind == ChannelKind.Input
            ? $"Effects on {channel.Name} only, before its level. Built-in effects, noise suppression included. Changes apply live."
            : $"Effects on {channel.Name} only, before its level. Built-in effects; plugins and noise suppression are for your voice. Changes apply live.";
        editor.SetEngineCapabilities(_host.Engine?.Info.Capabilities);
        editor.ShowDraft(channel.Chain);
        _editorHost.Content = editor;
        _editorHost.Visibility = Visibility.Visible;
        _listPage.Visibility = Visibility.Collapsed;
        EditorChanged?.Invoke();
        Motion.Enter(_editorHost, dy: Motion.Rise);
    }

    /// <summary>Back to the list; an edit still waiting is sent first.</summary>
    public void CloseEditor()
    {
        if (_editing is null) { return; }
        _ = SendChainAsync();
        ShownEditor?.CloseEditors();
        _editing = null;
        _editorHost.Visibility = Visibility.Collapsed;
        _listPage.Visibility = Visibility.Visible;
        EditorChanged?.Invoke();
        Motion.Enter(_listPage, dy: Motion.Rise);
        _ = RefreshAsync();
    }


    /// <summary>Sends the edited chain; one request at a time, the newest edit last.</summary>
    private async Task SendChainAsync()
    {
        if (_sendingChain || !_dirty || _draft is not { } chain || _editing is not { } id || _host.Engine is not { } engine) { return; }
        _sendingChain = true;
        _dirty = false;
        try
        {
            var list = await engine.SetChannelAsync(new(id, Chain: chain), _host.Lifetime);
            _channels = list.Channels;
            _audioRunning = list.Running;
        }
        catch (EngineException error) { _host.ShowMessage(error.Message); }
        catch (Exception e) when (e is IOException or OperationCanceledException or ObjectDisposedException) { }
        finally { _sendingChain = false; }
        if (_dirty) { await SendChainAsync(); }
    }
}
