using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Media;

namespace MicChain.App;

/// <summary>What the mixer needs from the window besides <see cref="IMixerHost"/>.</summary>
internal sealed record MixerActions(
    Action<double> SetSoundboardVolume,
    Func<int> SoundCount,
    Action OpenMicEffects,
    Action OpenSoundboard,
    Action ToggleMute);

/// <summary>
/// The Mixer page: a toolbar (the preset chip, a legend and Add source), a console of narrow
/// strips, one per source, each with an OUT lane (what others hear) and a MON lane (your own
/// ears) side by side, a master section, and an inspector for the selected strip: its sources,
/// its effects and its routing. Narrow windows put the inspector under the console.
/// </summary>
internal sealed partial class ChannelsView : UserControl
{
    private const string MixPrefix = "mix:";
    private readonly IMixerHost _host;
    private readonly MixerActions _actions;
    private readonly ResourceDictionary _theme = MixerTheme.Create();

    // Toolbar.
    private readonly Grid _toolbar = new() { ColumnSpacing = 12, Height = 52 };
    private readonly StackPanel _legend = new() { Orientation = Orientation.Horizontal, Spacing = 14, VerticalAlignment = VerticalAlignment.Center };
    private readonly Button _addSource = new() { Style = TextStyles.Get("AccentButtonStyle"), Height = 32, Padding = new(12, 0, 14, 0), CornerRadius = new(8), BorderThickness = new(0) };

    /// <summary>Where the window puts the preset chip and its Save button.</summary>
    public ContentControl PresetSlot { get; } = new() { VerticalAlignment = VerticalAlignment.Center, HorizontalContentAlignment = HorizontalAlignment.Stretch, IsTabStop = false };

    // Console.
    private readonly StackPanel _strips = new() { Orientation = Orientation.Horizontal, Spacing = 6 };
    private readonly ScrollViewer _consoleScroll;
    private readonly Border _console;
    private readonly ScaleTransform _masterOut = new() { ScaleY = 0 }, _masterMon = new() { ScaleY = 0 };
    private readonly TextBlock _peakText;
    private float _peakHold;
    private DateTime _peakAt;
    private float _outputPeak;

    // Inspector.
    private readonly Border _inspector;
    private readonly TextBlock _inspectorKicker, _inspectorName, _inspectorSub;
    private readonly SegmentedChoice _tabs = new() { Options = "Sources|Effects|Routing", Stretch = true, SelectedIndex = 0 };
    private readonly ScrollViewer _inspectorScroll = new() { HorizontalScrollMode = ScrollMode.Disabled, VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
    private readonly StackPanel _inspectorBody = new() { Spacing = 14, Padding = new(0, 4, 12, 12) };
    private readonly Button _collapse = new() { Width = 28, Height = 28, Padding = new(0), Visibility = Visibility.Collapsed };
    private readonly HyperlinkButton _howItWorks = new() { Content = "How it works", Padding = new(0, 2, 0, 2), FontSize = 12 };
    private readonly TeachingTip _howTip = new() { IsLightDismissEnabled = true, PreferredPlacement = TeachingTipPlacementMode.Top };
    private readonly List<Action> _inspectorUpdates = [];
    private bool _inspectorCollapsed;

    // Layout.
    private readonly Grid _body = new() { ColumnSpacing = 12, RowSpacing = 12 };
    private readonly ScrollViewer _bodyScroll;
    private readonly Grid _list;
    private bool? _stacked;

    private readonly ContentControl _editorHost = new() { HorizontalContentAlignment = HorizontalAlignment.Stretch, VerticalContentAlignment = VerticalAlignment.Stretch, IsTabStop = false, Visibility = Visibility.Collapsed };
    private readonly TextBlock _note = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly AppAudioView _appSources;
    private readonly DispatcherTimer _poll = new() { Interval = TimeSpan.FromMilliseconds(1500) };
    private readonly DispatcherTimer _meters = new() { Interval = TimeSpan.FromMilliseconds(80) };
    private readonly Dictionary<string, Strip> _byId = [];
    private IReadOnlyList<UserMixInfo> _userMixes = [];
    private IReadOnlyList<ChannelInfo> _channels = [];
    private MicMix? _mic;
    private IReadOnlyList<AppAudioInfo> _apps = [];
    private DeviceList _devices = new([]);
    private AudioState? _state;
    private string _selected = ChannelStrips.MicId;
    private bool _audioRunning, _active, _busy, _metering, _showing;
    // Replies finish on the thread pool, so a busy PC can deliver an older list
    // after a newer one. Only a list no later edit has overtaken may be shown,
    // or a fader would jump back and the next step would start from there.
    private int _edits;
    private string _shown = "\0";

    // The chain editors: one for app groups and the soundboard, one for the second input,
    // which may also have noise suppression. Made when first needed.
    private ChainEditor? _channelEditor, _voiceEditor;
    private readonly Dictionary<ChainEditor, TextBlock> _editorTitles = [];
    private readonly Dictionary<ChainEditor, TextBlock> _editorNotes = [];
    private string? _editing;
    private ChainConfig? _draft;
    private bool _dirty, _sendingChain;

    /// <summary>One console strip: the mic, a channel or one of the user's mixes.</summary>
    private sealed class Strip
    {
        public required string Id;
        public required Border Root;
        public required Button Header;
        public required TextBlock Tag;
        public required Grid Icon;
        public required TextBlock Name;
        public required TextBlock Sub;
        public MixerFader? Out, Mon;
        public MixerFader? Volume;
        public WindowsSession? Session;
        public required ToggleButton Mute;
        public Button? Fx;
        public required Button More;
        public StackPanel? Levels;
        public ChannelInfo? Channel;
        public UserMixInfo? Mix;
        public bool Visible = true;
    }

    /// <summary>A level in the inspector: a slider and its readout, sent once the slider rests.</summary>
    private sealed class LevelRow
    {
        public required Slider Slider;
        public required TextBlock Text;
        public required DispatcherTimer Send;
        public required Grid Root;
    }

    private sealed record DeviceChoice(string Id, string Name);

    public ChannelsView(IMixerHost host, MixerActions actions)
    {
        _host = host;
        _actions = actions;
        Resources.MergedDictionaries.Add(_theme);
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        VerticalContentAlignment = VerticalAlignment.Stretch;
        _appSources = new AppAudioView(host, _theme);
        _appSources.SelectionChanged += apps =>
        {
            _apps = apps;
            SyncSessions();
            UpdateVisibility();
            UpdateStrips();
            RunInspectorUpdates();
        };

        // ---- Toolbar: preset chip | legend + Add source ----------------------------------
        _toolbar.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        _toolbar.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        _toolbar.Children.Add(PresetSlot);
        _legend.Children.Add(Legend("OutSwatchStyle", "OUT", "others hear", "OutLabelStyle"));
        _legend.Children.Add(Legend("MonSwatchStyle", "MON", "your ears", "MonLabelStyle"));
        _legend.Margin = new(0, 0, 12, 0);
        ToolTipService.SetToolTip(_legend, "OUT goes to your mic. MON goes to your monitor. VOL changes Windows playback only.");
        _addSource.Content = "+ Add source";
        AutomationProperties.SetAutomationId(_addSource, "ChooseApps");
        AutomationProperties.SetName(_addSource, "Add source");
        ToolTipService.SetToolTip(_addSource, "Share an app, mix in a second input, or add an app group or a mix");
        var addMenu = new MenuFlyout { Placement = FlyoutPlacementMode.BottomEdgeAlignedRight };
        addMenu.Opening += (_, _) => FillAddMenu(addMenu);
        _addSource.Flyout = addMenu;
        var toolbarRight = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center, Children = { _legend, _addSource } };
        _toolbar.Children.Add(toolbarRight); Grid.SetColumn(toolbarRight, 1);
        _toolbar.SizeChanged += (_, e) =>
        {
            _legend.Visibility = e.NewSize.Width >= 660 ? Visibility.Visible : Visibility.Collapsed;
            _addSource.Content = e.NewSize.Width >= 420 ? "+ Add source" : "+";
            _addSource.Padding = e.NewSize.Width >= 420 ? new(12, 0, 14, 0) : new(12, 0, 12, 0);
        };

        // ---- Console: strips, then the master section -------------------------------------
        _consoleScroll = new ScrollViewer
        {
            Content = _strips, HorizontalScrollMode = ScrollMode.Auto, HorizontalScrollBarVisibility = ScrollBarVisibility.Auto,
            VerticalScrollMode = ScrollMode.Disabled, VerticalScrollBarVisibility = ScrollBarVisibility.Disabled,
            Padding = new(0, 0, 0, 4),
        };
        AutomationProperties.SetAutomationId(_consoleScroll, "ChannelScroll");
        AutomationProperties.SetAutomationId(_strips, "MixLevels");
        AutomationProperties.SetName(_strips, "Mixer strips");
        _peakText = new TextBlock { Text = "−∞", Style = MixerTheme.Style(_theme, "ReadoutTextStyle"), HorizontalAlignment = HorizontalAlignment.Center };
        var master = BuildMaster();
        var consoleGrid = new Grid { ColumnSpacing = 8 };
        consoleGrid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        consoleGrid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        consoleGrid.Children.Add(_consoleScroll);
        consoleGrid.Children.Add(master); Grid.SetColumn(master, 1);
        _console = TextStyles.Card(consoleGrid);
        _console.Padding = new(8);
        _consoleScroll.SizeChanged += (_, _) => FitStrips();
        _consoleScroll.PointerWheelChanged += (_, e) =>
        {
            // A plain wheel scrolls the strips sideways, as the console has no vertical scroll.
            if (!_consoleScroll.ScrollableWidth.Equals(0) && e.GetCurrentPoint(_consoleScroll).Properties.MouseWheelDelta is var delta and not 0
                && FocusedSlider() is null)
            {
                _consoleScroll.ChangeView(_consoleScroll.HorizontalOffset - delta, null, null);
                e.Handled = true;
            }
        };

        // ---- Inspector ----------------------------------------------------------------------
        _inspectorKicker = new TextBlock { Style = MixerTheme.Style(_theme, "MicroLabelStyle") };
        _inspectorName = TextStyles.Text("", TextStyles.Subtitle);
        _inspectorName.FontSize = 18;
        _inspectorSub = TextStyles.Text("", TextStyles.SecondaryCaption);
        var headerText = new StackPanel { Spacing = 2, Children = { _inspectorKicker, _inspectorName, _inspectorSub } };
        var header = new Grid { ColumnSpacing = 8, Margin = new(0, 0, 12, 0) };
        header.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        header.Children.Add(headerText);
        _collapse.Style = TextStyles.Get("QuietButtonStyle");
        _collapse.Content = new FontIcon { Glyph = "\uE70D", FontSize = 12 };
        AutomationProperties.SetName(_collapse, "Hide details");
        _collapse.Click += (_, _) => { _inspectorCollapsed = !_inspectorCollapsed; _stacked = null; ApplyLayout(); };
        header.Children.Add(_collapse); Grid.SetColumn(_collapse, 1);
        _tabs.Margin = new(0, 0, 12, 0);
        AutomationProperties.SetName(_tabs, "Details");
        AutomationProperties.SetAutomationId(_tabs, "InspectorTabs");
        _tabs.SelectionChanged += (_, _) => BuildInspector();
        _inspectorScroll.Content = _inspectorBody;
        AutomationProperties.SetAutomationId(_inspectorScroll, "InspectorScroll");
        _howItWorks.Margin = new(0, 0, 12, 0);
        _howItWorks.Click += (_, _) => _howTip.IsOpen = !_howTip.IsOpen;
        AutomationProperties.SetAutomationId(_howItWorks, "MixerHowItWorks");
        _howTip.Target = _howItWorks;
        var inspectorGrid = new Grid { RowSpacing = 12 };
        inspectorGrid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        inspectorGrid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        inspectorGrid.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        inspectorGrid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        inspectorGrid.Children.Add(header);
        inspectorGrid.Children.Add(_tabs); Grid.SetRow(_tabs, 1);
        inspectorGrid.Children.Add(_inspectorScroll); Grid.SetRow(_inspectorScroll, 2);
        inspectorGrid.Children.Add(_howItWorks); Grid.SetRow(_howItWorks, 3);
        _inspector = TextStyles.Card(inspectorGrid);
        _inspector.Padding = new(16, 14, 4, 10);
        AutomationProperties.SetName(_inspector, "Selected strip");

        // ---- Page ---------------------------------------------------------------------------
        _body.Children.Add(_console);
        _body.Children.Add(_inspector);
        _bodyScroll = new ScrollViewer
        {
            Content = _body, HorizontalScrollMode = ScrollMode.Disabled, VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
            VerticalScrollMode = ScrollMode.Auto,
        };
        _bodyScroll.SizeChanged += (_, _) => ApplyLayout();
        _list = new Grid { RowSpacing = 4, Children = { _toolbar, _note, _bodyScroll, _howTip } };
        _list.RowDefinitions.Add(new() { Height = GridLength.Auto });
        _list.RowDefinitions.Add(new() { Height = GridLength.Auto });
        _list.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        Grid.SetRow(_note, 1);
        Grid.SetRow(_bodyScroll, 2);
        _note.Margin = new(0, 0, 0, 8);
        Content = new Grid { Children = { _list, _editorHost } };
        _poll.Tick += async (_, _) => await RefreshAsync();
        _meters.Tick += async (_, _) => await PollMetersAsync();
        Loaded += (_, _) => UpdatePolling();
        Unloaded += (_, _) => StopPolling();
        Render();
    }

    private StackPanel Legend(string swatch, string code, string words, string labelStyle) => new()
    {
        Orientation = Orientation.Horizontal, Spacing = 6, VerticalAlignment = VerticalAlignment.Center,
        Children =
        {
            new Border { Style = MixerTheme.Style(_theme, swatch), VerticalAlignment = VerticalAlignment.Center },
            new TextBlock { Text = code, Style = MixerTheme.Style(_theme, labelStyle) },
            new TextBlock { Text = words, Style = MixerTheme.Style(_theme, "MicroLabelStyle") },
        },
    };

    private Border BuildMaster()
    {
        Grid Meter(ScaleTransform scale, string code, string fill, string label, string tip)
        {
            var bar = new Border
            {
                Width = 6, Style = MixerTheme.Style(_theme, "MeterTrackStyle"), HorizontalAlignment = HorizontalAlignment.Center,
                Child = new Border { Style = MixerTheme.Style(_theme, fill), RenderTransformOrigin = new(0.5, 1), RenderTransform = scale },
            };
            ToolTipService.SetToolTip(bar, tip);
            var grid = new Grid { RowSpacing = 6 };
            grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
            grid.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
            grid.Children.Add(new TextBlock { Text = code, Style = MixerTheme.Style(_theme, label), TextWrapping = TextWrapping.NoWrap, HorizontalAlignment = HorizontalAlignment.Center });
            grid.Children.Add(bar); Grid.SetRow(bar, 1);
            return grid;
        }
        var meters = new Grid { ColumnSpacing = 6 };
        meters.ColumnDefinitions.Add(new());
        meters.ColumnDefinitions.Add(new());
        var outMeter = Meter(_masterOut, "OUT", "OutFillStyle", "OutLabelStyle", "What others hear: yap's output, after every effect");
        var monMeter = Meter(_masterMon, "MON", "MonFillStyle", "MonLabelStyle", "Your monitor: the loudest source you hear through yap");
        meters.Children.Add(outMeter);
        meters.Children.Add(monMeter); Grid.SetColumn(monMeter, 1);
        var grid = new Grid { RowSpacing = 8, Width = 74 };
        grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        grid.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        grid.Children.Add(new TextBlock { Text = "MASTER", Style = MixerTheme.Style(_theme, "MicroLabelStyle"), HorizontalAlignment = HorizontalAlignment.Center, Margin = new(0, 8, 0, 0) });
        grid.Children.Add(meters); Grid.SetRow(meters, 1);
        var peak = new StackPanel { Spacing = 2, Children = { _peakText, new TextBlock { Text = "PEAK dB", Style = MixerTheme.Style(_theme, "MicroLabelStyle"), HorizontalAlignment = HorizontalAlignment.Center } } };
        ToolTipService.SetToolTip(peak, "The loudest moment of what others hear in the last two seconds, in dB below full scale");
        grid.Children.Add(peak); Grid.SetRow(peak, 2);
        var border = new Border { Style = MixerTheme.Style(_theme, "StripStyle"), Padding = new(6, 0, 6, 10), Child = grid };
        AutomationProperties.SetName(border, "Master");
        return border;
    }

    // ---- Public surface used by the window ------------------------------------------------

    public void JumpTo(bool apps)
    {
        if (apps) { ShareApps(); return; }
        Select(ChannelStrips.MicId);
        _byId.GetValueOrDefault(ChannelStrips.MicId)?.Out?.Slider.Focus(FocusState.Keyboard);
    }

    public void PushMicPeak(float peak)
    {
        if (!_active || _editing is not null || _byId.GetValueOrDefault(ChannelStrips.MicId) is not { } mic) { return; }
        mic.Out?.Peak(peak);
        mic.Mon?.Peak(peak);
    }

    /// <summary>yap's output peak: the master OUT meter and the peak readout.</summary>
    public void PushOutputPeak(float peak)
    {
        if (!_active || _editing is not null) { return; }
        _outputPeak = peak;
        UpdateMaster();
    }

    private void UpdateMaster()
    {
        var fraction = ChannelStrips.MeterFraction(_outputPeak);
        if (_masterOut.ScaleY != fraction) { _masterOut.ScaleY = fraction; }
        var monitor = _byId.Values.Where(s => s.Visible && s.Mon is not null).Select(s => s.Mon!.Sent).DefaultIfEmpty(0).Max();
        var mon = ChannelStrips.MeterFraction((float)monitor);
        if (_masterMon.ScaleY != mon) { _masterMon.ScaleY = mon; }
        var now = DateTime.UtcNow;
        if (_outputPeak >= _peakHold || now - _peakAt > TimeSpan.FromSeconds(2)) { _peakHold = _outputPeak; _peakAt = now; }
        var text = ChannelStrips.PeakText(_peakHold);
        if (_peakText.Text != text) { _peakText.Text = text; }
    }

    /// <summary>Pause both discovery and meters when the page is hidden.</summary>
    public bool Active
    {
        get => _active;
        set
        {
            if (_active == value) { return; }
            _active = value;
            UpdatePolling();
        }
    }

    /// <summary>The chain editors made so far, for the window to style and size.</summary>
    public void SetEditorWidth(double width)
    {
        if (_channelEditor is not null) { _channelEditor.LogicalWidth = width; }
        if (_voiceEditor is not null) { _voiceEditor.LogicalWidth = width; }
    }

    public IEnumerable<ChainEditor> Editors => new[] { _channelEditor, _voiceEditor }.OfType<ChainEditor>();

    /// <summary>The editor showing a channel's chain, or null while the console shows.</summary>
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

    /// <summary>A new state: the mic strip, its effects and the second input's device list.</summary>
    public void ShowState(AudioState? state)
    {
        _state = state;
        if (state?.Status != AudioStatus.Running)
        {
            foreach (var strip in _byId.Values) { strip.Out?.Peak(0); strip.Mon?.Peak(0); }
            _outputPeak = 0;
            UpdateMaster();
        }
        _appSources.ShowState(state);
        UpdateStrips();
        RunInspectorUpdates();
    }

    public void ShowDevices(DeviceList devices)
    {
        _devices = devices;
        _appSources.ShowDevices(devices);
        RunInspectorUpdates();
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

    private bool UserMixesSupported => _host.Engine?.Info.Capabilities?.Contains(UserMixes.Capability) == true;

    private async Task RefreshAsync()
    {
        if (_busy || _host.Engine is not { } engine) { if (_host.Engine is null) { Render(); } return; }
        if (!Supported) { Render(); return; }
        _busy = true;
        try
        {
            var edits = _edits;
            var list = await engine.GetChannelsAsync(_host.Lifetime);
            if (_host.Engine == engine && edits == _edits) { Show(list); }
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
                if (!_byId.TryGetValue(id, out var strip)) { continue; }
                var shown = strip.Channel?.Enabled == false ? 0 : peak;
                strip.Out?.Peak(shown);
                strip.Mon?.Peak(shown);
            }
            UpdateMaster();
        }
        catch (Exception e) when (e is EngineException or IOException or OperationCanceledException or ObjectDisposedException) { }
        finally { _metering = false; }
    }

    private void Show(ChannelList list)
    {
        _channels = list.Channels;
        _appSources.ShowChannels(list);
        _mic = list.Mic;
        _userMixes = list.Mixes ?? [];
        _audioRunning = list.Running;
        Render();
    }

    // ---- Building the console --------------------------------------------------------------

    private void Render()
    {
        string? problem = _host.Engine is null ? "Connect to the audio engine to use mic and monitor routing."
            : !Supported ? "This audio engine has no mixer. Quit yap from the tray and open it again to update it." : null;
        _note.Text = problem ?? string.Empty;
        _note.Visibility = problem is null ? Visibility.Collapsed : Visibility.Visible;
        _addSource.IsEnabled = problem is null;
        var key = problem is null
            ? string.Join('|', _channels.Select(c => $"{c.Id}:{c.Name}")) + "#" + string.Join('|', _userMixes.Select(m => $"{m.Id}:{m.Name}"))
            : problem;
        var rebuilt = key != _shown;
        if (rebuilt)
        {
            _shown = key;
            _byId.Clear();
            _strips.Children.Clear();
            AddStrip(BuildStrip(ChannelStrips.MicId, null, "Mic"));
            foreach (var channel in problem is null ? _channels : [])
            {
                var strip = BuildStrip(channel.Id, channel.Kind, channel.Name);
                strip.Channel = channel;
                AddStrip(strip);
            }
            foreach (var mix in problem is null ? _userMixes : [])
            {
                var strip = BuildMixStrip(mix);
                AddStrip(strip);
            }
            SyncSessions();
            if (!_byId.ContainsKey(_selected)) { _selected = ChannelStrips.MicId; }
            FitStrips();
        }
        foreach (var channel in _channels)
        {
            if (_byId.TryGetValue(channel.Id, out var strip)) { strip.Channel = channel; }
        }
        foreach (var mix in _userMixes)
        {
            if (_byId.TryGetValue(MixPrefix + mix.Id, out var strip)) { strip.Mix = mix; }
        }
        UpdateVisibility();
        UpdateStrips();
        if (rebuilt) { BuildInspector(); } else { RunInspectorUpdates(); }
    }

    private void AddStrip(Strip strip)
    {
        _byId[strip.Id] = strip;
        _strips.Children.Add(strip.Root);
    }

    /// <summary>A strip: its header (tag, name and one line), the OUT and MON lanes, then M, FX and ···.</summary>
    private Strip BuildStrip(string id, ChannelKind? kind, string name)
    {
        var (header, icon, tag, title, sub) = StripHeader(id, ChannelStrips.Tag(kind), name);
        var outLane = new MixerFader(_theme, id, monitor: false, level => SendMixAsync(id, stream: level));
        var monLane = new MixerFader(_theme, id, monitor: true, level => SendMixAsync(id, monitor: level));
        outLane.Rename(name, ChannelStrips.MixTip(kind, false));
        monLane.Rename(name, ChannelStrips.MixTip(kind, true));
        var lanes = new Grid { ColumnSpacing = 2 };
        lanes.ColumnDefinitions.Add(new());
        lanes.ColumnDefinitions.Add(new());
        lanes.Children.Add(outLane.Root);
        lanes.Children.Add(monLane.Root); Grid.SetColumn(monLane.Root, 1);

        var mute = new ToggleButton { Content = "M", Style = MixerTheme.Style(_theme, "StripToggleStyle") };
        ApplyStripMuteStyle(mute);
        AutomationProperties.SetAutomationId(mute, "Mute-" + id);
        var fx = new Button { Content = "FX", Style = MixerTheme.Style(_theme, "StripButtonStyle") };
        AutomationProperties.SetAutomationId(fx, "Effects-" + id);
        var more = new Button { Content = "···", Style = MixerTheme.Style(_theme, "StripButtonStyle") };
        AutomationProperties.SetAutomationId(more, "SourceOptions-" + id);
        AutomationProperties.SetName(more, $"{name} options");
        ToolTipService.SetToolTip(more, $"{name} options");
        var strip = new Strip
        {
            Id = id, Root = null!, Header = header, Icon = icon, Tag = tag, Name = title, Sub = sub, Out = outLane, Mon = monLane,
            Mute = mute, Fx = fx, More = more,
        };
        strip.Root = StripRoot(header, lanes, Buttons(mute, fx, more));
        mute.Click += async (_, _) =>
        {
            if (strip.Channel is null) { mute.IsChecked = _state?.Settings.Muted == true; _actions.ToggleMute(); return; }
            await SetAsync(new(strip.Channel.Id, Muted: mute.IsChecked == true));
        };
        fx.Click += (_, _) =>
        {
            if (strip.Channel is null) { _actions.OpenMicEffects(); }
            else { OpenEditor(strip.Channel); }
        };
        var menu = new MenuFlyout { Placement = FlyoutPlacementMode.BottomEdgeAlignedLeft };
        menu.Opening += (_, _) => FillStripMenu(strip, menu);
        more.Flyout = menu;
        return strip;
    }

    /// <summary>One of the user's mixes: what is in it, its mute and its menu.</summary>
    private Strip BuildMixStrip(UserMixInfo mix)
    {
        var id = MixPrefix + mix.Id;
        var (header, icon, tag, title, sub) = StripHeader(id, "MIX", mix.Name);
        var levels = new StackPanel { Spacing = 5 };
        var caption = new TextBlock { Text = "IN THIS MIX", Style = MixerTheme.Style(_theme, "MicroLabelStyle") };
        var body = new StackPanel { Spacing = 8, Children = { caption, levels } };
        var mute = new ToggleButton { Content = "M", Style = MixerTheme.Style(_theme, "StripToggleStyle") };
        ApplyStripMuteStyle(mute);
        AutomationProperties.SetAutomationId(mute, "Mute-" + id);
        var outputs = new Button { Content = "OUT", Style = MixerTheme.Style(_theme, "StripButtonStyle") };
        AutomationProperties.SetName(outputs, $"Outputs of {mix.Name}");
        ToolTipService.SetToolTip(outputs, "Where this mix plays: a virtual cable a recorder or chat app uses as its mic");
        var more = new Button { Content = "···", Style = MixerTheme.Style(_theme, "StripButtonStyle") };
        AutomationProperties.SetName(more, $"{mix.Name} options");
        ToolTipService.SetToolTip(more, $"{mix.Name} options");
        var strip = new Strip { Id = id, Root = null!, Header = header, Icon = icon, Tag = tag, Name = title, Sub = sub, Mute = mute, More = more, Levels = levels, Mix = mix };
        strip.Root = StripRoot(header, body, Buttons(mute, outputs, more));
        mute.Click += async (_, _) => { if (strip.Mix is { } m) { await SetMixAsync(new(m.Id, Muted: mute.IsChecked == true)); } };
        outputs.Click += (_, _) => Select(id, tab: 2);
        var menu = new MenuFlyout { Placement = FlyoutPlacementMode.BottomEdgeAlignedLeft };
        menu.Opening += (_, _) => FillStripMenu(strip, menu);
        more.Flyout = menu;
        return strip;
    }

    private (Button Header, Grid Icon, TextBlock Tag, TextBlock Name, TextBlock Sub) StripHeader(string id, string tagText, string name)
    {
        var tag = new TextBlock { Text = tagText, Style = MixerTheme.Style(_theme, "TagTextStyle") };
        var tile = new Grid { Width = 30, Height = 30, HorizontalAlignment = HorizontalAlignment.Center, Children = { new Border { Style = MixerTheme.Style(_theme, "TagStyle"), Child = tag } } };
        var title = TextStyles.Text(name, TextStyles.BodyStrong);
        title.FontSize = 13;
        var sub = TextStyles.Text("", TextStyles.TertiaryCaption);
        sub.FontSize = 11;
        title.TextAlignment = sub.TextAlignment = TextAlignment.Center;
        var grid = new StackPanel { Spacing = 2, Children = { tile, title, sub } };
        var header = new Button
        {
            Content = grid, Style = TextStyles.Get("QuietButtonStyle"), Padding = new(4),
            CornerRadius = new(8), BorderThickness = new(0),
            HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch,
        };
        header.Resources["ButtonBackground"] = new SolidColorBrush(Microsoft.UI.Colors.Transparent);
        AutomationProperties.SetAutomationId(header, "Strip-" + id);
        AutomationProperties.SetName(header, $"{name}: show details");
        header.Click += (_, _) => Select(id);
        return (header, tile, tag, title, sub);
    }

    private Border StripRoot(UIElement header, UIElement body, UIElement buttons)
    {
        var grid = new Grid { RowSpacing = 8 };
        grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        grid.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        grid.Children.Add(header);
        grid.Children.Add(body); Grid.SetRow((FrameworkElement)body, 1);
        grid.Children.Add(buttons); Grid.SetRow((FrameworkElement)buttons, 2);
        return new Border { Style = MixerTheme.Style(_theme, "StripStyle"), Padding = new(4, 4, 4, 6), Width = ChannelStrips.StripWidth, Child = grid };
    }

    private static Grid Buttons(params FrameworkElement[] buttons)
    {
        var grid = new Grid { ColumnSpacing = 4, Margin = new(2, 0, 2, 0) };
        for (var i = 0; i < buttons.Length; i++)
        {
            grid.ColumnDefinitions.Add(new());
            if (buttons[i] is Control action)
            {
                action.CornerRadius = new(8);
                action.BorderThickness = new(0);
                action.ClearValue(Control.BackgroundProperty);
            }
            grid.Children.Add(buttons[i]);
            Grid.SetColumn(buttons[i], i);
        }
        return grid;
    }

    private static void ApplyStripMuteStyle(ToggleButton mute)
    {
        mute.Resources.MergedDictionaries.Add(StripToggleSurfaceColors());
        mute.Resources.MergedDictionaries.Add(MixerTheme.MuteColors());
    }

    private static ResourceDictionary StripToggleSurfaceColors() => (ResourceDictionary)Microsoft.UI.Xaml.Markup.XamlReader.Load("""
        <ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                            xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
         <ResourceDictionary.ThemeDictionaries>
          <ResourceDictionary x:Key="Default">
           <SolidColorBrush x:Key="ToggleButtonBackground" Color="#393D3B"/>
           <SolidColorBrush x:Key="ToggleButtonBackgroundPointerOver" Color="#474D49"/>
           <SolidColorBrush x:Key="ToggleButtonBackgroundPressed" Color="#2B302D"/>
           <SolidColorBrush x:Key="ToggleButtonBackgroundDisabled" Color="#303431"/>
           <SolidColorBrush x:Key="ToggleButtonForeground" Color="#F6F8F6"/>
          </ResourceDictionary>
          <ResourceDictionary x:Key="Light">
           <SolidColorBrush x:Key="ToggleButtonBackground" Color="#E3E7E2"/>
           <SolidColorBrush x:Key="ToggleButtonBackgroundPointerOver" Color="#D5DCD4"/>
           <SolidColorBrush x:Key="ToggleButtonBackgroundPressed" Color="#C5CEC4"/>
           <SolidColorBrush x:Key="ToggleButtonBackgroundDisabled" Color="#ECEFEB"/>
           <SolidColorBrush x:Key="ToggleButtonForeground" Color="#181C19"/>
          </ResourceDictionary>
          <ResourceDictionary x:Key="HighContrast">
           <SolidColorBrush x:Key="ToggleButtonBackground" Color="{ThemeResource SystemColorButtonFaceColor}"/>
           <SolidColorBrush x:Key="ToggleButtonBackgroundPointerOver" Color="{ThemeResource SystemColorHighlightColor}"/>
           <SolidColorBrush x:Key="ToggleButtonBackgroundPressed" Color="{ThemeResource SystemColorHighlightColor}"/>
           <SolidColorBrush x:Key="ToggleButtonForeground" Color="{ThemeResource SystemColorButtonTextColor}"/>
          </ResourceDictionary>
         </ResourceDictionary.ThemeDictionaries>
        </ResourceDictionary>
        """);

    /// <summary>Which strips show: the second input while it is on, app groups with apps; whatever is selected.</summary>
    private void UpdateVisibility()
    {
        var changed = false;
        foreach (var strip in _byId.Values)
        {
            var visible = strip.Channel switch
            {
                { Kind: ChannelKind.Apps } c => ChannelStrips.ShowGroup(c, _apps, advanced: false) || _selected == strip.Id,
                { Kind: ChannelKind.Input } c => c.Enabled == true || _selected == strip.Id,
                _ => true,
            };
            if (visible == strip.Visible) { continue; }
            strip.Visible = visible;
            strip.Root.Visibility = visible ? Visibility.Visible : Visibility.Collapsed;
            changed = true;
        }
        if (changed) { FitStrips(); }
    }

    /// <summary>Strips share the console's width, down to a minimum; beyond that it scrolls.</summary>
    private void FitStrips()
    {
        var count = _byId.Values.Count(s => s.Visible);
        var width = ChannelStrips.StripWidthFor(_consoleScroll.ActualWidth, count, _strips.Spacing);
        foreach (var strip in _byId.Values)
        {
            if (strip.Root.Width != width) { strip.Root.Width = width; }
        }
    }

    /// <summary>Values on every strip: levels, mute, effects, the line under the name.</summary>
    private void UpdateStrips()
    {
        var problem = _host.Engine is null || !Supported;
        var sounds = _actions.SoundCount();
        foreach (var strip in _byId.Values)
        {
            strip.Root.Style = MixerTheme.Style(_theme, strip.Id == _selected ? "SelectedStripStyle" : "StripStyle");
            if (strip.Session is not null) { continue; }
            if (strip.Mix is { } mix) { UpdateMixStrip(strip, mix); continue; }
            if (strip.Channel is { } channel)
            {
                var (stream, monitor) = ChannelStrips.Mix(channel);
                var mixes = MixesSupported && channel.Stream is not null && channel.Enabled != false;
                strip.Out!.Enabled = strip.Mon!.Enabled = mixes;
                strip.Out.Show(stream);
                strip.Mon.Show(monitor);
                var name = channel.Kind == ChannelKind.Apps && channel.Id == "apps" && ChannelStrips.Members(channel, _apps) is { Count: 1 } only ? only[0] : channel.Name;
                if (channel.Kind == ChannelKind.Apps)
                {
                    AppIcons.Show(strip.Icon, ChannelStrips.GroupIcon(channel.Id, _apps), 28);
                    AutomationProperties.SetName(strip.Header, $"{name}: show details");
                }
                SetText(strip.Name, name);
                SetText(strip.Sub, ChannelStrips.Sub(channel, _apps, sounds));
                ToolTipService.SetToolTip(strip.Sub, ChannelStrips.Status(channel, _apps, _audioRunning));
                Mute(strip, channel.Muted, channel.Name);
                strip.Mute.IsEnabled = !problem && channel.Enabled != false;
                var count = ChannelStrips.ActiveEffects(channel.Chain);
                Effects(strip, count, ChannelStrips.Effects(channel.Chain));
                strip.Fx!.IsEnabled = channel.Enabled != false;
            }
            else
            {
                // The mic.
                strip.Out!.Enabled = strip.Mon!.Enabled = !problem && MixesSupported && _mic is not null;
                if (_mic is { } mic) { strip.Out.Show(mic.Stream); strip.Mon.Show(mic.Monitor); }
                var device = _state?.Streams?.Capture.DeviceName ?? _devices.Devices.FirstOrDefault(d => d.Id == _state?.Settings.CaptureDeviceId)?.Name;
                SetText(strip.Sub, _state is null ? "Disconnected" : _state.Settings.Muted ? "Muted" : device ?? "Your microphone");
                ToolTipService.SetToolTip(strip.Sub, ChannelStrips.MicStatus(_state, _mic));
                Mute(strip, _state?.Settings.Muted == true, "your mic");
                strip.Mute.IsEnabled = _state is not null;
                var chain = _state?.Settings.Chain ?? new(false, []);
                Effects(strip, ChannelStrips.ActiveEffects(chain), $"Effects on your voice: {ChannelStrips.Effects(chain)}. Opens the Mic page.");
            }
        }
        UpdateInspectorHeader();
    }

    private void UpdateMixStrip(Strip strip, UserMixInfo mix)
    {
        SetText(strip.Name, mix.Name);
        var sub = mix.Outputs.Count switch
        {
            0 => "No output yet",
            1 => mix.Outputs[0].DeviceName ?? "1 output",
            var n => $"{n} outputs",
        };
        SetText(strip.Sub, mix.Muted ? "Muted" : sub);
        ToolTipService.SetToolTip(strip.Sub, UserMixes.Status(mix, _channels, _audioRunning, _state?.Settings.Muted == true));
        Mute(strip, mix.Muted, mix.Name);
        // What is in the mix: the mic and each channel above 0%, as name and percent.
        var rows = new List<(string Name, float Level)>();
        if (mix.Mic > 0) { rows.Add(("Mic", mix.Mic)); }
        foreach (var channel in _channels)
        {
            var level = UserMixes.Level(mix, channel.Id);
            if (level > 0 && channel.Enabled != false) { rows.Add((channel.Name, level)); }
        }
        var key = string.Join('|', rows.Select(r => $"{r.Name}{ChannelStrips.MixPercent(r.Level)}"));
        if (strip.Levels!.Tag as string == key) { return; }
        strip.Levels.Tag = key;
        strip.Levels.Children.Clear();
        if (rows.Count == 0) { strip.Levels.Children.Add(TextStyles.Text("Silent", TextStyles.TertiaryCaption)); }
        foreach (var (name, level) in rows)
        {
            var row = new Grid { ColumnSpacing = 6 };
            row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            var label = TextStyles.Text(name, TextStyles.SecondaryCaption);
            var value = new TextBlock { Text = $"{ChannelStrips.MixPercent(level):0}", Style = MixerTheme.Style(_theme, "ReadoutTextStyle"), FontSize = 11 };
            row.Children.Add(label);
            row.Children.Add(value); Grid.SetColumn(value, 1);
            var bar = new Border { Height = 2, Style = MixerTheme.Style(_theme, "MeterTrackStyle"), Margin = new(0, 2, 0, 0) };
            bar.Child = new Border { Style = MixerTheme.Style(_theme, "OutFillStyle"), HorizontalAlignment = HorizontalAlignment.Left, Width = 0 };
            var holder = new StackPanel { Children = { row, bar } };
            bar.SizeChanged += (_, e) => ((Border)bar.Child).Width = e.NewSize.Width * Math.Clamp(level, 0, 1);
            strip.Levels.Children.Add(holder);
        }
    }

    private static void SetText(TextBlock block, string text)
    {
        if (block.Text == text) { return; }
        block.Text = text;
    }

    private void Mute(Strip strip, bool muted, string name)
    {
        strip.Mute.IsChecked = muted;
        var tip = strip.Channel is null && strip.Mix is null
            ? muted ? "Your mic is muted everywhere: click to unmute" : "Mute your mic everywhere (the footer's mute)"
            : muted ? $"{name} is muted: click to unmute" : $"Mute {name} in every mix";
        ToolTipService.SetToolTip(strip.Mute, tip);
        AutomationProperties.SetName(strip.Mute, muted ? $"Unmute {name}" : $"Mute {name}");
    }

    private void Effects(Strip strip, int count, string tip)
    {
        if (strip.Fx is not { } fx) { return; }
        // Accent text when the strip runs effects.
        var style = MixerTheme.Style(_theme, count > 0 ? "StripAccentButtonStyle" : "StripButtonStyle");
        if (!ReferenceEquals(fx.Style, style)) { fx.Style = style; }
        fx.Content = count > 0 ? $"FX{count}" : "FX";
        ToolTipService.SetToolTip(fx, tip);
        AutomationProperties.SetName(fx, count > 0 ? $"Effects, {count} on" : "Effects");
    }

    // ---- Menus -------------------------------------------------------------------------------

    private void FillAddMenu(MenuFlyout menu)
    {
        menu.Items.Clear();
        var share = new MenuFlyoutItem { Text = "Share an app…", Icon = new FontIcon { Glyph = "\uE7F4" } };
        ToolTipService.SetToolTip(share, "Send an app's sound, such as music or a game, to others");
        share.Click += (_, _) => ShareApps();
        menu.Items.Add(share);
        if (_byId.Values.FirstOrDefault(s => s.Channel?.Kind == ChannelKind.Input) is { } input)
        {
            var on = input.Channel!.Enabled == true;
            var second = new MenuFlyoutItem { Text = on ? "Second input…" : "Mix in a second input…", Icon = new FontIcon { Glyph = "\uE720" } };
            ToolTipService.SetToolTip(second, "A second microphone, an instrument or another recording device");
            AutomationProperties.SetAutomationId(second, "AddSecondInput");
            second.Click += (_, _) => Select(input.Id, tab: 0);
            menu.Items.Add(second);
        }
        menu.Items.Add(new MenuFlyoutSeparator());
        var groups = _channels.Count(c => c.Kind == ChannelKind.Apps);
        var group = new MenuFlyoutItem { Text = "New app group…", Icon = new FontIcon { Glyph = "\uE71D" }, IsEnabled = groups < 5 };
        AutomationProperties.SetAutomationId(group, "AddAppGroup");
        ToolTipService.SetToolTip(group, groups < 5 ? "Put some apps in a strip of their own, such as music or a game, with its own levels and effects" : "yap has room for 5 app groups");
        group.Click += (_, _) => NameFlyout("New app group", "Add", "Music", async name =>
            await RunAsync(engine => engine.AddChannelGroupAsync(name, _host.Lifetime), $"Added {name}. Add apps to it in Sources.", select: true)).ShowAt(_addSource);
        menu.Items.Add(group);
        if (UserMixesSupported)
        {
            var room = _userMixes.Count < UserMixes.MaxMixes;
            var mix = new MenuFlyoutItem { Text = "New mix…", Icon = new FontIcon { Glyph = "\uE8F1" }, IsEnabled = room };
            AutomationProperties.SetAutomationId(mix, "AddMix");
            ToolTipService.SetToolTip(mix, room
                ? "Another mix besides OUT and MON, such as a recording or a chat without music, on a cable of its own"
                : $"yap has room for {UserMixes.MaxMixes} mixes of your own");
            mix.Click += (_, _) => NameFlyout("New mix", "Add", "Recording", async name =>
                await RunAsync(engine => engine.AddMixAsync(name, _host.Lifetime), $"Added {name}, with your voice in it. Pick a cable for it in Routing.", select: true, mix: true)).ShowAt(_addSource);
            menu.Items.Add(mix);
        }
    }

    private void FillStripMenu(Strip strip, MenuFlyout menu)
    {
        menu.Items.Clear();
        MenuFlyoutItem Item(string text, string glyph, Action click)
        {
            var item = new MenuFlyoutItem { Text = text, Icon = new FontIcon { Glyph = glyph } };
            item.Click += (_, _) => click();
            menu.Items.Add(item);
            return item;
        }
        Item("Details", "\uE946", () => Select(strip.Id, tab: 0));
        if (strip.Mix is { } mix)
        {
            Item("Outputs…", "\uE7F3", () => Select(strip.Id, tab: 2));
            menu.Items.Add(new MenuFlyoutSeparator());
            Item("Rename…", "\uE8AC", () => NameFlyout("Rename mix", "Rename", mix.Name, async name => await SetMixAsync(new(mix.Id, Name: name))).ShowAt(strip.More));
            Item("Remove mix", "\uE74D", () => _ = RunAsync(engine => engine.RemoveMixAsync(mix.Id, _host.Lifetime), $"Removed {mix.Name}. Its outputs stopped."));
            return;
        }
        if (strip.Channel is not { } channel)
        {
            Item("Mic effects", "\uE9E9", _actions.OpenMicEffects);
            if (_userMixes.Count > 0) { Item("Sends to your mixes…", "\uE8F1", () => Select(strip.Id, tab: 2)); }
            return;
        }
        Item("Effects…", "\uE9E9", () => OpenEditor(channel)).IsEnabled = channel.Enabled != false;
        Item("Level and sends…", "\uE9E9", () => Select(strip.Id, tab: 2)).Icon = new FontIcon { Glyph = "\uE8F1" };
        switch (channel.Kind)
        {
            case ChannelKind.Soundboard:
                Item("Open Soundboard", "\uE7F6", _actions.OpenSoundboard);
                break;
            case ChannelKind.Input:
                menu.Items.Add(new MenuFlyoutSeparator());
                Item(channel.Enabled == true ? "Turn off second input" : "Turn on second input", "\uE7E8",
                    () => _ = SetAsync(new(channel.Id, Enabled: channel.Enabled != true)));
                break;
            case ChannelKind.Apps:
                Item("Add an app…", "\uE710", () => { Select(strip.Id, tab: 0); _appSources.OpenAdd(); });
                if (channel.Id != "apps")
                {
                    menu.Items.Add(new MenuFlyoutSeparator());
                    Item("Rename…", "\uE8AC", () => NameFlyout("Rename group", "Rename", channel.Name, async name => await SetAsync(new(channel.Id, Name: name))).ShowAt(strip.More));
                    Item("Remove group", "\uE74D", () => _ = RunAsync(engine => engine.RemoveChannelGroupAsync(channel.Id, _host.Lifetime),
                        $"Removed {channel.Name}. Its apps are back in the App audio strip."));
                }
                break;
        }
    }

    /// <summary>Shows the app list for the default group, with the picker of apps open.</summary>
    private void ShareApps()
    {
        var target = _byId.Values.FirstOrDefault(s => s.Channel is { Kind: ChannelKind.Apps } c && (_selected == s.Id))
            ?? _byId.Values.FirstOrDefault(s => s.Channel?.Id == "apps");
        if (target is null) { _host.ShowMessage("This audio engine can't share apps. Restart yap to update it."); return; }
        Select(target.Id, tab: 0);
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () => _appSources.OpenAdd());
    }

    // ---- Selection and inspector -----------------------------------------------------------

    private void Select(string id, int? tab = null)
    {
        if (!_byId.ContainsKey(id)) { return; }
        var changed = _selected != id;
        _selected = id;
        if (_inspectorCollapsed) { _inspectorCollapsed = false; _stacked = null; ApplyLayout(); }
        UpdateVisibility();
        UpdateStrips();
        if (tab is { } index && _tabs.SelectedIndex != index) { _tabs.SelectedIndex = index; } // rebuilds
        else if (changed) { BuildInspector(); }
        var strip = _byId[id];
        strip.Root.StartBringIntoView(new BringIntoViewOptions { AnimationDesired = true });
        if (_stacked == true) { _inspector.StartBringIntoView(); }
    }

    private void UpdateInspectorHeader()
    {
        if (!_byId.TryGetValue(_selected, out var strip)) { return; }
        SetText(_inspectorKicker, strip.Session is null ? $"{strip.Tag.Text} · SELECTED" : "WINDOWS PLAYBACK");
        SetText(_inspectorName, strip.Name.Text);
        SetText(_inspectorSub, ToolTipService.GetToolTip(strip.Sub) as string ?? strip.Sub.Text);
        _inspectorSub.TextWrapping = TextWrapping.Wrap;
        _inspectorSub.MaxLines = 2;
    }

    private void RunInspectorUpdates()
    {
        _showing = true;
        try { foreach (var update in _inspectorUpdates) { update(); } }
        finally { _showing = false; }
    }

    /// <summary>The inspector's body for the selected strip and tab, built afresh; values come from <see cref="RunInspectorUpdates"/>.</summary>
    private void BuildInspector()
    {
        Detach(_appSources);
        Detach(_appSources.SpeakerSettings);
        _inspectorBody.Children.Clear();
        _inspectorUpdates.Clear();
        UpdateInspectorHeader();
        _tabs.Visibility = !(_stacked == true && _inspectorCollapsed) && _byId.GetValueOrDefault(_selected)?.Session is null
            ? Visibility.Visible : Visibility.Collapsed;
        if (_byId.GetValueOrDefault(_selected) is { Session: not null } windows)
        {
            BuildSessionInspector(windows);
            _inspectorScroll.ChangeView(null, 0, null, true);
            return;
        }
        if (!_byId.TryGetValue(_selected, out var strip) || _host.Engine is null || !Supported)
        {
            _inspectorBody.Children.Add(TextStyles.Text(_note.Text, TextStyles.SecondaryCaption, wrap: true));
            return;
        }
        var tab = Math.Max(0, _tabs.SelectedIndex);
        if (strip.Mix is not null) { BuildMix(strip, tab); }
        else if (strip.Channel is { } channel) { BuildChannel(strip, channel, tab); }
        else { BuildMic(tab); }
        _howTip.Title = strip.Channel?.Kind == ChannelKind.Apps && tab == 0 ? "Hiding apps from your speakers" : "How the mixer works";
        _howTip.Subtitle = strip.Channel?.Kind == ChannelKind.Apps && tab == 0 ? QuietOutput.Explanation : HowItWorks;
        _inspectorScroll.ChangeView(null, 0, null, true);
        RunInspectorUpdates();
    }

    private const string HowItWorks =
        "VOL changes Windows playback only. On shared strips, OUT goes to your mic and MON goes to your monitor. " +
        "Drag a fader, use the arrow keys, or click its number to type a percent. M mutes a strip. FX opens its effects. " +
        "Select a strip to see its sources, effects and routing here.";

    private void BuildMic(int tab)
    {
        switch (tab)
        {
            case 0:
                var device = TextStyles.Text("", TextStyles.Body, wrap: true);
                var status = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
                _inspectorUpdates.Add(() =>
                {
                    device.Text = _state?.Streams?.Capture.DeviceName ?? _devices.Devices.FirstOrDefault(d => d.Id == _state?.Settings.CaptureDeviceId)?.Name ?? "No microphone chosen";
                    status.Text = ChannelStrips.MicStatus(_state, _mic);
                });
                Add(Section("INPUT", device, status,
                    TextStyles.Text("Choose your microphone in the footer or Settings › Audio.", TextStyles.TertiaryCaption, wrap: true)));
                break;
            case 1:
                Add(ChainSummary(() => _state?.Settings.Chain ?? new(false, []), "Open Mic page", _actions.OpenMicEffects,
                    "Your voice's effects live on the Mic page, where you can edit them in full."));
                break;
            default:
                AddSends(null, "Mic", null);
                Add(TextStyles.Text("OUT and MON for your voice are the two faders on its strip. Input and output devices are in the footer and Settings › Audio.", TextStyles.TertiaryCaption, wrap: true));
                break;
        }
    }

    private void BuildChannel(Strip strip, ChannelInfo channel, int tab)
    {
        var id = channel.Id;
        ChannelInfo Current() => _byId.TryGetValue(id, out var s) && s.Channel is { } c ? c : channel;
        switch (tab)
        {
            case 0 when channel.Kind == ChannelKind.Apps:
                _appSources.Group = id;
                Add(_appSources);
                if (_host.Engine?.Info.Capabilities?.Contains(QuietOutput.Capability) == true)
                {
                    _appSources.ShowSpeakerSettings = true;
                    Add(_appSources.SpeakerSettings);
                }
                break;
            case 0 when channel.Kind == ChannelKind.Input:
                Add(Section("SOURCE", InputSource(Current)));
                break;
            case 0:
                var count = TextStyles.Text("", TextStyles.Body);
                _inspectorUpdates.Add(() => count.Text = ChannelStrips.Sub(Current(), _apps, _actions.SoundCount()));
                var open = new Button { Content = "Open Soundboard", CornerRadius = new(8), BorderThickness = new(0) };
                open.Click += (_, _) => _actions.OpenSoundboard();
                Add(Section("SOUNDS", count,
                    TextStyles.Text("Sounds you play go to the mixes at this strip's levels.", TextStyles.SecondaryCaption, wrap: true), open));
                break;
            case 1:
                Add(ChainSummary(() => Current().Chain, "Open effects", () => OpenEditor(Current()),
                    channel.Kind == ChannelKind.Input
                        ? "Built-in effects on this input only, before its level. Noise suppression included."
                        : "Built-in effects on this strip only, before its level. Plugins and noise suppression are for your voice."));
                break;
            default:
                var trim = NewLevel(channel.Kind switch { ChannelKind.Apps => "Group", ChannelKind.Soundboard => "Volume", _ => "Level" },
                    $"{channel.Name} level", "Its level before OUT, MON and your mixes. Double-click for 100%.", ChannelStrips.MaxPercent,
                    async level =>
                    {
                        // The soundboard's level is its volume, which the soundboard keeps and sends.
                        if (Current().Kind == ChannelKind.Soundboard) { _actions.SetSoundboardVolume(level); return; }
                        await SetAsync(new(id, Level: level));
                    }, percentScale: true);
                _inspectorUpdates.Add(() => ShowLevel(trim, (float)ChannelStrips.Percent(Current().Level) / 100, ChannelStrips.MaxPercent));
                Add(Section("TRIM", trim.Root));
                if (channel.Kind == ChannelKind.Input) { Add(Section("BUFFER", InputBuffer(Current))); }
                AddSends(id, channel.Name, channel.Kind);
                break;
        }
    }

    private void BuildMix(Strip strip, int tab)
    {
        var mixId = strip.Mix!.Id;
        UserMixInfo Current() => _userMixes.FirstOrDefault(m => m.Id == mixId) ?? strip.Mix!;
        switch (tab)
        {
            case 0:
                var rows = new StackPanel { Spacing = 6 };
                var mic = NewLevel("Mic", $"Mic in {strip.Mix.Name}", UserMixes.SendTip(strip.Mix.Name, null), 100, level => SetMixAsync(new(mixId, Mic: level)));
                _inspectorUpdates.Add(() => ShowLevel(mic, Current().Mic, 100));
                rows.Children.Add(mic.Root);
                foreach (var channel in _channels)
                {
                    var channelId = channel.Id;
                    var row = NewLevel(Caption(channel.Name), $"{channel.Name} in {strip.Mix.Name}", UserMixes.SendTip(strip.Mix.Name, channel.Kind), 100,
                        level => SetMixAsync(new(mixId, Levels: new Dictionary<string, double> { [channelId] = level })));
                    _inspectorUpdates.Add(() =>
                    {
                        ShowLevel(row, UserMixes.Level(Current(), channelId), 100);
                        row.Root.Visibility = _channels.FirstOrDefault(c => c.Id == channelId)?.Enabled == false ? Visibility.Collapsed : Visibility.Visible;
                    });
                    rows.Children.Add(row.Root);
                }
                Add(Section("IN THIS MIX", rows));
                break;
            case 1:
                Add(TextStyles.Text("A mix has no effects of its own. Each source's effects apply before its level.", TextStyles.SecondaryCaption, wrap: true));
                break;
            default:
                var outputs = new StackPanel { Spacing = 2 };
                var lines = new StackPanel { Spacing = 2 };
                _inspectorUpdates.Add(() => FillOutputs(Current(), outputs, lines));
                Add(Section("OUTPUTS", outputs, lines,
                    TextStyles.Text("Each mix plays on cables of its own: an app that records or chats picks the cable's recording side as its mic. A cable carries one mix. Muting yap silences every mix.", TextStyles.TertiaryCaption, wrap: true)));
                break;
        }
    }

    private void Add(UIElement element) => _inspectorBody.Children.Add(element);

    private StackPanel Section(string title, params UIElement[] children)
    {
        var panel = new StackPanel { Spacing = 8 };
        panel.Children.Add(new TextBlock { Text = title, Style = MixerTheme.Style(_theme, "MicroLabelStyle") });
        foreach (var child in children) { Detach(child); panel.Children.Add(child); }
        return panel;
    }

    private static void Detach(UIElement element)
    {
        switch (VisualTreeHelper.GetParent(element) ?? (element as FrameworkElement)?.Parent)
        {
            case Panel panel: panel.Children.Remove(element); break;
            case Border border: border.Child = null; break;
            case ContentControl control: control.Content = null; break;
        }
    }

    /// <summary>The effects on a strip in a short list, and a button to the full editor.</summary>
    private StackPanel ChainSummary(Func<ChainConfig> chain, string action, Action open, string note)
    {
        var list = new StackPanel { Spacing = 6 };
        _inspectorUpdates.Add(() =>
        {
            var current = chain();
            var key = string.Join('|', current.Effects.Select(e => $"{PresetDiff.Name(e)}{e.Enabled}")) + current.Bypassed;
            if (list.Tag as string == key) { return; }
            list.Tag = key;
            list.Children.Clear();
            if (current.Effects.Count == 0) { list.Children.Add(TextStyles.Text("No effects yet", TextStyles.SecondaryCaption)); }
            foreach (var effect in current.Effects)
            {
                var on = effect.Enabled && !current.Bypassed;
                var row = new Grid { ColumnSpacing = 8 };
                row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
                row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
                row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
                var dot = new Border { Style = MixerTheme.Style(_theme, on ? "OutSwatchStyle" : "MeterTrackStyle"), Width = 8, Height = 8, CornerRadius = new(4), VerticalAlignment = VerticalAlignment.Center };
                var name = TextStyles.Text(PresetDiff.Name(effect), TextStyles.Body);
                var state = new TextBlock { Text = on ? "ON" : current.Bypassed ? "BYP" : "OFF", Style = MixerTheme.Style(_theme, on ? "OutLabelStyle" : "MicroLabelStyle") };
                row.Children.Add(dot);
                row.Children.Add(name); Grid.SetColumn(name, 1);
                row.Children.Add(state); Grid.SetColumn(state, 2);
                list.Children.Add(row);
            }
        });
        var button = new Button { Content = action, Style = TextStyles.Get("AccentButtonStyle"), HorizontalAlignment = HorizontalAlignment.Stretch, CornerRadius = new(8), BorderThickness = new(0) };
        AutomationProperties.SetAutomationId(button, "InspectorOpenEffects");
        button.Click += (_, _) => open();
        return Section("CHAIN", list, button, TextStyles.Text(note, TextStyles.TertiaryCaption, wrap: true));
    }

    /// <summary>Levels of a strip (or the mic, <paramref name="channelId"/> null) in each of the user's mixes.</summary>
    private void AddSends(string? channelId, string name, ChannelKind? kind)
    {
        if (_userMixes.Count == 0) { return; }
        var rows = new StackPanel { Spacing = 6 };
        foreach (var mix in _userMixes)
        {
            var mixId = mix.Id;
            var row = NewLevel(Caption(mix.Name), $"{name} in {mix.Name}", UserMixes.SendTip(mix.Name, kind), 100,
                level => SetMixAsync(channelId is null ? new(mixId, Mic: level) : new(mixId, Levels: new Dictionary<string, double> { [channelId] = level })));
            _inspectorUpdates.Add(() =>
            {
                if (_userMixes.FirstOrDefault(m => m.Id == mixId) is not { } current) { return; }
                ShowLevel(row, channelId is null ? current.Mic : UserMixes.Level(current, channelId), 100);
            });
            rows.Children.Add(row.Root);
        }
        Add(Section("SENDS TO YOUR MIXES", rows));
    }

    /// <summary>The second input's switch and device.</summary>
    private StackPanel InputSource(Func<ChannelInfo> channel)
    {
        var enabled = new ToggleSwitch { OnContent = null, OffContent = null, MinWidth = 0, Margin = new(0, 0, -12, 0), VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(enabled, "Mix in a second input");
        AutomationProperties.SetAutomationId(enabled, "SecondInputEnabled");
        enabled.Toggled += async (_, _) =>
        {
            if (_showing || enabled.IsOn == (channel().Enabled == true)) { return; }
            await SetAsync(new(channel().Id, Enabled: enabled.IsOn));
        };
        var title = TextStyles.Text("Mix in a second input", TextStyles.Body, wrap: true);
        var row = new Grid { ColumnSpacing = 12 };
        row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        row.Children.Add(title);
        row.Children.Add(enabled); Grid.SetColumn(enabled, 1);
        var device = new ComboBox { PlaceholderText = "Choose an input", HorizontalAlignment = HorizontalAlignment.Stretch, DisplayMemberPath = nameof(DeviceChoice.Name), MinWidth = 0 };
        AutomationProperties.SetName(device, "Second input device");
        AutomationProperties.SetAutomationId(device, "SecondInputDevice");
        ToolTipService.SetToolTip(device, "A second microphone, an instrument or another recording device. Windows turns it to stereo at your mic's rate.");
        device.SelectionChanged += async (_, _) =>
        {
            if (_showing || device.SelectedItem is not DeviceChoice choice || choice.Id == channel().DeviceId) { return; }
            await SetAsync(new(channel().Id, DeviceId: choice.Id, DeviceName: choice.Name));
        };
        var status = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
        _inspectorUpdates.Add(() =>
        {
            var c = channel();
            if (enabled.IsOn != (c.Enabled == true)) { enabled.IsOn = c.Enabled == true; }
            FillDevices(device, c);
            device.Visibility = c.Enabled == true ? Visibility.Visible : Visibility.Collapsed;
            status.Text = ChannelStrips.Status(c, _apps, _audioRunning);
        });
        return new StackPanel { Spacing = 8, Children = { row, device, status } };
    }

    private ComboBox InputBuffer(Func<ChannelInfo> channel)
    {
        var buffer = new ComboBox { HorizontalAlignment = HorizontalAlignment.Stretch, ItemsSource = ChannelStrips.Buffers.Select(b => b.Label).ToList(), MinWidth = 0 };
        AutomationProperties.SetName(buffer, "Second input buffer");
        AutomationProperties.SetAutomationId(buffer, "SecondInputBuffer");
        buffer.SelectionChanged += async (_, _) =>
        {
            if (_showing || buffer.SelectedIndex < 0) { return; }
            var choice = ChannelStrips.Buffers[buffer.SelectedIndex];
            ToolTipService.SetToolTip(buffer, choice.Tip);
            if (choice.Buffer == channel().Buffer) { return; }
            await SetAsync(new(channel().Id, Buffer: choice.Buffer));
        };
        _inspectorUpdates.Add(() =>
        {
            var c = channel();
            var index = ChannelStrips.Buffers.ToList().FindIndex(b => b.Buffer == (c.Buffer ?? EngineClient.InputBuffer.Steady));
            if (buffer.SelectedIndex != index) { buffer.SelectedIndex = index; }
            ToolTipService.SetToolTip(buffer, ChannelStrips.Buffers[Math.Max(index, 0)].Tip);
            buffer.IsEnabled = c.Enabled == true;
        });
        return buffer;
    }

    /// <summary>The recording devices, the mic's marked; a saved device that is gone stays listed.</summary>
    private void FillDevices(ComboBox combo, ChannelInfo channel)
    {
        var mic = _state?.Streams?.Capture.DeviceId ?? _state?.Settings.CaptureDeviceId;
        var choices = _devices.Devices.Where(d => d.Flow == DataFlow.Capture).OrderBy(d => d.Name)
            .Select(d => new DeviceChoice(d.Id, string.Equals(d.Id, mic, StringComparison.OrdinalIgnoreCase) ? $"{d.Name} (your mic)" : d.Name)).ToList();
        if (channel.DeviceId is { Length: > 0 } saved && choices.All(c => c.Id != saved))
        {
            choices.Add(new(saved, AudioNotices.Unavailable(channel.DeviceName)));
        }
        var key = string.Join('|', choices.Select(c => c.Id + c.Name));
        if (combo.Tag as string != key) { combo.Tag = key; combo.ItemsSource = choices; }
        var chosen = choices.FirstOrDefault(c => c.Id == channel.DeviceId);
        if (!Equals(combo.SelectedItem, chosen)) { combo.SelectedItem = chosen; }
    }

    /// <summary>A mix's outputs as switches; one that plays the stream, the monitor or another mix cannot be picked.</summary>
    private void FillOutputs(UserMixInfo mix, StackPanel outputs, StackPanel lines)
    {
        var main = _state?.Streams?.Render.DeviceId ?? _state?.Settings.RenderDeviceId;
        // A monitor on the Windows default output has no ID here; the engine refuses it when it plays.
        var monitor = _state?.Settings is { MonitorEnabled: true } settings ? settings.MonitorDeviceId : null;
        var hearing = _state?.Settings.Headphones is { Enabled: true } headphones ? headphones.SourceDeviceId : null;
        var choices = UserMixes.Devices(_devices.Devices, _userMixes, mix, main, monitor, hearing);
        var full = mix.Outputs.Count >= UserMixes.MaxOutputs;
        var key = string.Join('|', choices.Select(c => $"{c.Id}{c.Chosen}{c.Taken}")) + full;
        if (outputs.Tag as string != key)
        {
            outputs.Tag = key;
            outputs.Children.Clear();
            if (choices.Count == 0) { outputs.Children.Add(TextStyles.Text("No playback devices", TextStyles.SecondaryCaption)); }
            foreach (var choice in choices)
            {
                var box = new CheckBox
                {
                    Content = choice.Taken is { } why ? $"{choice.Name} · {why}" : choice.Name, IsChecked = choice.Chosen,
                    IsEnabled = choice.Chosen || (choice.Taken is null && !full), MinWidth = 0,
                };
                if (choice.Taken is not null) { ToolTipService.SetToolTip(box, "A cable carries one mix: Windows would add the two together."); }
                box.Click += async (_, _) => await SetMixAsync(new(mix.Id, Outputs: UserMixes.Toggle(mix, choice, box.IsChecked == true)));
                outputs.Children.Add(box);
            }
        }
        lines.Children.Clear();
        foreach (var output in mix.Outputs)
        {
            var line = TextStyles.Text(UserMixes.OutputStatus(output, _devices.Devices, _audioRunning), TextStyles.SecondaryCaption, wrap: true);
            lines.Children.Add(line);
        }
        if (full) { lines.Children.Add(TextStyles.Text($"A mix plays on at most {UserMixes.MaxOutputs} outputs.", TextStyles.TertiaryCaption)); }
    }

    /// <summary>A mix's name as a slider's caption: short enough to leave the slider room.</summary>
    private static string Caption(string name) => name.Length > 12 ? $"{name[..11]}…" : name;

    /// <summary>A labelled slider with a mono readout; <paramref name="send"/> gets the level (0 to max/100) once it rests.</summary>
    private LevelRow NewLevel(string label, string name, string tip, double max, Func<double, Task> send, bool percentScale = false)
    {
        var slider = new Slider { Minimum = 0, Maximum = max, StepFrequency = 1, SmallChange = 1, LargeChange = 10, IsThumbToolTipEnabled = false, VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(slider, name);
        ToolTipService.SetToolTip(slider, tip);
        var caption = TextStyles.Text(label, TextStyles.SecondaryCaption);
        caption.Width = 64;
        caption.VerticalAlignment = VerticalAlignment.Center;
        ToolTipService.SetToolTip(caption, name);
        var text = new TextBlock { Text = "100", Style = MixerTheme.Style(_theme, "ReadoutTextStyle"), Width = 30, TextAlignment = TextAlignment.Right, VerticalAlignment = VerticalAlignment.Center };
        var root = new Grid { ColumnSpacing = 8 };
        root.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        root.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        root.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        root.Children.Add(caption);
        root.Children.Add(slider); Grid.SetColumn(slider, 1);
        root.Children.Add(text); Grid.SetColumn(text, 2);
        var timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(150) };
        timer.Tick += async (_, _) =>
        {
            timer.Stop();
            await send(percentScale ? ChannelStrips.Level(slider.Value) : ChannelStrips.MixLevel(slider.Value));
        };
        slider.ValueChanged += (_, e) =>
        {
            text.Text = $"{e.NewValue:0}";
            if (_showing) { return; }
            // Sent once the slider rests, not on every step.
            timer.Stop(); timer.Start();
        };
        slider.DoubleTapped += (_, _) => slider.Value = 100;
        return new LevelRow { Slider = slider, Text = text, Send = timer, Root = root };
    }

    /// <summary>Shows a level (linear), unless the user is moving its slider or a change waits to be sent.</summary>
    private void ShowLevel(LevelRow row, float level, double max)
    {
        var percent = Math.Clamp(Math.Round(level * 100), 0, max);
        if (row.Slider.FocusState == FocusState.Unfocused && !row.Send.IsEnabled && Math.Abs(row.Slider.Value - percent) >= 1)
        {
            var showing = _showing;
            _showing = true;
            try { row.Slider.Value = percent; }
            finally { _showing = showing; }
        }
        row.Text.Text = $"{row.Slider.Value:0}";
    }

    // ---- Layout --------------------------------------------------------------------------

    /// <summary>
    /// Wide: the console fills the width and the inspector sits on its right. Narrow: the
    /// inspector moves under the console, and can be folded away. Short windows scroll.
    /// </summary>
    private void ApplyLayout()
    {
        var width = _bodyScroll.ActualWidth;
        var height = _bodyScroll.ActualHeight;
        if (width <= 0 || height <= 0) { return; }
        var stacked = width < ChannelStrips.DockedInspectorWidth;
        if (_stacked != stacked)
        {
            _stacked = stacked;
            _body.ColumnDefinitions.Clear();
            _body.RowDefinitions.Clear();
            if (stacked)
            {
                _body.RowDefinitions.Add(new() { Height = GridLength.Auto });
                _body.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
                Grid.SetColumn(_inspector, 0);
                Grid.SetRow(_inspector, 1);
            }
            else
            {
                _body.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
                _body.ColumnDefinitions.Add(new() { Width = new(ChannelStrips.InspectorWidth) });
                Grid.SetColumn(_inspector, 1);
                Grid.SetRow(_inspector, 0);
            }
            _collapse.Visibility = stacked ? Visibility.Visible : Visibility.Collapsed;
        }
        if (stacked)
        {
            _inspectorScroll.Visibility = _tabs.Visibility = _howItWorks.Visibility = _inspectorCollapsed ? Visibility.Collapsed : Visibility.Visible;
            ((FontIcon)_collapse.Content).Glyph = _inspectorCollapsed ? "\uE70E" : "\uE70D";
            AutomationProperties.SetName(_collapse, _inspectorCollapsed ? "Show details" : "Hide details");
            var console = _inspectorCollapsed ? Math.Max(260, height - 96) : Math.Clamp(height * 0.56, 260, 420);
            _console.Height = console;
            _inspector.MinHeight = _inspectorCollapsed ? 0 : 290;
            _body.Height = Math.Max(height, console + 12 + (_inspectorCollapsed ? 84 : 290));
        }
        else
        {
            _inspectorScroll.Visibility = _tabs.Visibility = _howItWorks.Visibility = Visibility.Visible;
            _console.ClearValue(HeightProperty);
            _inspector.MinHeight = 0;
            _body.Height = Math.Max(height, 300);
        }
        if (_byId.GetValueOrDefault(_selected)?.Session is not null) { _tabs.Visibility = Visibility.Collapsed; }
    }

    private Slider? FocusedSlider() =>
        Microsoft.UI.Xaml.Input.FocusManager.GetFocusedElement(XamlRoot) is Slider slider && _strips.Children.Any(c => IsAncestor(c, slider)) ? slider : null;

    private static bool IsAncestor(DependencyObject ancestor, DependencyObject element)
    {
        for (var current = element; current is not null; current = VisualTreeHelper.GetParent(current))
        {
            if (current == ancestor) { return true; }
        }
        return false;
    }

    // ---- Sending ---------------------------------------------------------------------------

    private Task SendMixAsync(string id, double? stream = null, double? monitor = null) =>
        SetAsync(new(id, Stream: stream, Monitor: monitor));

    private Task SetAsync(ChannelPatch patch) => RunAsync(engine => engine.SetChannelAsync(patch, _host.Lifetime), null);

    private Task SetMixAsync(MixPatch patch) => RunAsync(engine => engine.SetMixAsync(patch, _host.Lifetime), null);

    private async Task RunAsync(Func<EngineConnection, Task<ChannelList>> send, string? done, bool select = false, bool mix = false)
    {
        if (_host.Engine is not { } engine) { return; }
        try
        {
            var edit = ++_edits;
            var list = await send(engine);
            if (_host.Engine == engine && edit == _edits) { Show(list); }
            if (select && list.Id is { Length: > 0 } added) { Select(mix ? MixPrefix + added : added, tab: mix ? 2 : 0); }
            if (done is not null) { _host.ShowMessage(done); }
        }
        catch (EngineException error) { _host.ShowMessage(error.Message); await RefreshAsync(); }
        catch (Exception e) when (e is IOException or OperationCanceledException or ObjectDisposedException) { }
    }

    /// <summary>A small form that asks for a name, for adding or renaming a group or a mix.</summary>
    private static Flyout NameFlyout(string title, string action, string initial, Func<string, Task> done)
    {
        var flyout = new Flyout { Placement = FlyoutPlacementMode.BottomEdgeAlignedRight };
        var box = new TextBox { Header = "Name", MaxLength = 40, Width = 240, PlaceholderText = initial };
        var go = new Button { Content = action, Style = TextStyles.Get("AccentButtonStyle"), HorizontalAlignment = HorizontalAlignment.Right, CornerRadius = new(8), BorderThickness = new(0) };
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
        flyout.Opened += (_, _) => { box.Focus(FocusState.Programmatic); box.SelectAll(); };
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
        var title = TextStyles.Text("", TextStyles.BodyStrong);
        title.TextTrimming = TextTrimming.CharacterEllipsis;
        title.VerticalAlignment = VerticalAlignment.Center;
        var label = new Grid { ColumnSpacing = 8 };
        label.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        label.ColumnDefinitions.Add(new());
        label.Children.Add(new FontIcon { Glyph = "\uE72B", FontSize = 16, VerticalAlignment = VerticalAlignment.Center });
        label.Children.Add(title); Grid.SetColumn(title, 1);
        back.Content = label;
        AutomationProperties.SetAutomationId(back, "ChannelEffectsBack");
        ToolTipService.SetToolTip(back, "Back to Mixer");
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
        UpdatePolling();
        _draft = channel.Chain;
        _dirty = false;
        _editorTitles[editor].Text = channel.Name;
        AutomationProperties.SetName((Button)editor.TitleSlot.Content, $"{channel.Name} effects. Back to Mixer");
        _editorNotes[editor].Text = channel.Kind == ChannelKind.Input
            ? $"Effects on {channel.Name} only, before its level. Built-in effects, noise suppression included. Changes apply live."
            : $"Effects on {channel.Name} only, before its level. Built-in effects; plugins and noise suppression are for your voice. Changes apply live.";
        editor.SetEngineCapabilities(_host.Engine?.Info.Capabilities);
        editor.ShowDraft(channel.Chain);
        _editorHost.Content = editor;
        _editorHost.Visibility = Visibility.Visible;
        _list.Visibility = Visibility.Collapsed;
        EditorChanged?.Invoke();
        Motion.Enter(_editorHost, dy: Motion.Rise);
    }

    /// <summary>Back to the console; an edit still waiting is sent first.</summary>
    public void CloseEditor()
    {
        if (_editing is null) { return; }
        var id = _editing;
        _ = SendChainAsync();
        ShownEditor?.CloseEditors();
        _editing = null;
        UpdatePolling();
        _editorHost.Visibility = Visibility.Collapsed;
        _list.Visibility = Visibility.Visible;
        EditorChanged?.Invoke();
        Motion.Enter(_bodyScroll, dy: Motion.Rise);
        _byId.GetValueOrDefault(id)?.Fx?.Focus(FocusState.Programmatic);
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
