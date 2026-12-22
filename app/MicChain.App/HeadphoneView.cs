using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;

namespace MicChain.App;

/// <summary>
/// The Headphones page uses the same chain editor as Mic. Its card shows whether
/// the headphone path is set up, on and hearing what Windows plays, and offers
/// the one next step (<see cref="HeadphoneGuide"/>).
/// </summary>
internal sealed class HeadphoneView : UserControl
{
    public ChainEditor Editor { get; } = new(headphones: true);
    private readonly ToggleSwitch _enabled = new() { OnContent = null, OffContent = null, MinWidth = 0, Width = 40, HorizontalAlignment = HorizontalAlignment.Right };
    private readonly TextBlock _route = TextStyles.Text("", TextStyles.SecondaryCaption);
    private readonly Ellipse _dot = new() { Width = 8, Height = 8, Margin = new(0, 6, 0, 0), VerticalAlignment = VerticalAlignment.Top };
    private readonly TextBlock _message = TextStyles.Text("", TextStyles.Caption, wrap: true);
    private readonly Button _action = new() { CornerRadius = new(8), BorderThickness = new(0) };
    private readonly Button _devices = new() { CornerRadius = new(8), BorderThickness = new(0) };
    private readonly Grid _heading = new() { ColumnSpacing = 8 };
    private readonly Action<HeadphoneConfiguration> _configure;
    private readonly Action<HeadphoneAction> _act;
    private static readonly Windows.UI.Color ProblemColor = Windows.UI.Color.FromArgb(255, 232, 72, 85);
    private HeadphoneSettings? _settings;
    private AudioState? _state;
    private ChainConfig? _chain;
    private bool _connected;
    private readonly PlaybackOverview _playback = new();
    private HeadphoneGuidance? _guidance;
    private DeviceList _devicesList = new([]);
    private string? _microphoneOutput;
    private bool _syncing, _allowed = true;

    public HeadphoneView(Action<HeadphoneConfiguration> configure, Action<HeadphoneAction> act)
    {
        _configure = configure;
        _act = act;
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        VerticalContentAlignment = VerticalAlignment.Stretch;
        Editor.SidebarPresets.Children.Add(BuildCard());
        Editor.SetPlaybackHint();
        var overview = new Button { Content = "Overview", CornerRadius = new(8), BorderThickness = new(0) };
        AutomationProperties.SetName(overview, "Playback overview");
        Editor.SetOverviewButton(overview);
        Editor.Overview = _playback;
        Editor.OverviewSignal = _playback.ShowSignal;
        Editor.DraftEdited += (_, chain) =>
        {
            _chain = chain;
            _playback.UpdateChain(chain);
        };
        _playback.Devices.Click += (_, _) =>
        {
            if (_devices.Flyout is Flyout flyout) { flyout.ShowAt(_playback.Devices); }
        };
        _playback.FixAction.Click += (_, _) =>
        {
            if (_guidance?.Action is { } action and not HeadphoneAction.None and not HeadphoneAction.SetUp) { _act(action); }
        };
        _playback.BandChanged += (band, gainDb) => Editor.AdjustPlaybackEq(band, gainDb);
        _playback.ResetEqClicked += () => Editor.AdjustPlaybackEq(null, 0);
        _playback.OpenDetailedEqClicked += () => Editor.OpenPlaybackEq();
        Editor.ShowOverview();
        Content = Editor;
    }

    private Border BuildCard()
    {
        AutomationProperties.SetAutomationId(_enabled, "HeadphoneEnabled");
        AutomationProperties.SetName(_enabled, "Headphone EQ");
        ToolTipService.SetToolTip(_enabled, "Turn headphone EQ on or off");
        _enabled.Toggled += (_, _) =>
        {
            if (_syncing || _settings is not { } settings) { return; }
            _configure(new(_enabled.IsOn, settings.SourceDeviceId, settings.OutputDeviceId, settings.GainDb));
        };
        _route.TextTrimming = TextTrimming.CharacterEllipsis;
        AutomationProperties.SetAutomationId(_route, "HeadphoneRoute");
        AutomationProperties.SetAutomationId(_message, "HeadphoneStatus");
        AutomationProperties.SetLiveSetting(_message, AutomationLiveSetting.Polite);
        AutomationProperties.SetAutomationId(_action, "HeadphoneAction");
        _action.Style = TextStyles.Get("AccentButtonStyle");
        _action.Click += (_, _) =>
        {
            if (_guidance?.Action is { } action and not HeadphoneAction.None) { _act(action); }
        };
        AutomationProperties.SetAutomationId(_devices, "HeadphoneDevices");
        ToolTipService.SetToolTip(_devices, "Choose where the sound comes from and your headphones");
        var flyout = new Flyout { Placement = Microsoft.UI.Xaml.Controls.Primitives.FlyoutPlacementMode.BottomEdgeAlignedLeft };
        flyout.Opening += (_, _) => { if (_settings is { } settings) { flyout.Content = DeviceForm(settings, flyout); } };
        _devices.Flyout = flyout;

        _heading.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        _heading.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var title = TextStyles.Text("Headphone EQ", TextStyles.BodyStrong);
        title.VerticalAlignment = VerticalAlignment.Center;
        _heading.Children.Add(title);
        _heading.Children.Add(_enabled); Grid.SetColumn(_enabled, 1);
        var status = new Grid { ColumnSpacing = 8 };
        status.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        status.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        status.Children.Add(_dot);
        status.Children.Add(_message); Grid.SetColumn(_message, 1);
        var buttons = new FlowPanel { Spacing = 8, Margin = new(0, 2, 0, 0) };
        buttons.Children.Add(_action);
        buttons.Children.Add(_devices);
        var body = new StackPanel { Spacing = 6, Children = { _heading, buttons, _route, status } };
        var card = TextStyles.Card(body);
        card.Padding = new(12, 10, 12, 12);
        AutomationProperties.SetName(card, "Headphone EQ status");
        return card;
    }

    public void ShowDevices(DeviceList devices) { _devicesList = devices; Render(); }

    public void SyncChain(ChainConfig chain)
    {
        _chain = chain;
        _playback.UpdateChain(chain);
    }

    /// <summary>Opens the device form, as its Devices button does; for the footer's headphone EQ menu.</summary>
    public void OpenDevices()
    {
        if (_devices.Visibility == Visibility.Visible && _devices.IsEnabled && _devices.XamlRoot is not null) { _devices.Flyout?.ShowAt(_devices); }
    }

    public void ShowState(AudioState? state, bool connected)
    {
        _settings = state?.Settings.Headphones;
        _microphoneOutput = state?.Streams?.Render.DeviceId ?? state?.Settings.RenderDeviceId;
        Editor.ActiveSampleRate = state?.Headphones?.Streams?.SampleRate;
        _state = state;
        _connected = connected;
        Render();
    }

    public void SetControlsEnabled(bool enabled)
    {
        _allowed = enabled;
        Render();
    }

    private void Render()
    {
        // Windows' default output and device names change without a new state.
        var guide = _guidance = HeadphoneGuide.Evaluate(_connected, _settings, _state?.Headphones, _devicesList);
        var ready = _settings is not null && guide.Stage is not (HeadphoneStage.Disconnected or HeadphoneStage.Unsupported);
        var setUp = ready && guide.Stage != HeadphoneStage.NotSetUp;
        _syncing = true;
        _enabled.IsOn = _settings?.Enabled == true;
        _syncing = false;
        _enabled.Visibility = setUp ? Visibility.Visible : Visibility.Collapsed;
        _enabled.IsEnabled = _allowed && setUp;
        _route.Text = guide.Route ?? string.Empty;
        _route.Visibility = guide.Route is null ? Visibility.Collapsed : Visibility.Visible;
        ToolTipService.SetToolTip(_route, guide.Route);
        _message.Text = guide.Message;
        // The footer's status colours: running, needs attention, broken; grey while off.
        _dot.Fill = guide.Tone switch
        {
            HeadphoneTone.Good => new SolidColorBrush(Windows.UI.Color.FromArgb(255, 166, 255, 0)),
            HeadphoneTone.Caution => new SolidColorBrush(Windows.UI.Color.FromArgb(255, 255, 196, 0)),
            HeadphoneTone.Problem => new SolidColorBrush(ProblemColor),
            // Mid grey reads on light and dark; a theme brush looked up here follows the app, not the window.
            _ => new SolidColorBrush(Windows.UI.Color.FromArgb(255, 138, 138, 138)),
        };
        // Setting up is the device form itself; any other fix is its own button.
        var setUpFirst = guide.Action == HeadphoneAction.SetUp && guide.Stage == HeadphoneStage.NotSetUp;
        _action.Visibility = guide.Action is HeadphoneAction.None or HeadphoneAction.SetUp ? Visibility.Collapsed : Visibility.Visible;
        _action.Content = guide.ActionLabel;
        AutomationProperties.SetName(_action, guide.ActionLabel ?? string.Empty);
        _action.IsEnabled = _allowed;
        _heading.Visibility = setUpFirst ? Visibility.Collapsed : Visibility.Visible;
        _devices.Content = setUpFirst ? "Set up headphone EQ" : guide.Action == HeadphoneAction.SetUp ? "Change devices" : "Devices";
        // The name starts with the visible label, for speech input.
        AutomationProperties.SetName(_devices, setUpFirst ? "Set up headphone EQ" : guide.Action == HeadphoneAction.SetUp ? "Change devices" : "Devices for headphone EQ");
        // Restyling re-applies the template, which would close an open device form.
        var style = TextStyles.Get(setUpFirst || guide.Stage == HeadphoneStage.Failed ? "AccentButtonStyle" : "DefaultButtonStyle");
        if (_devices.Style != style) { _devices.Style = style; }
        _devices.Visibility = ready ? Visibility.Visible : Visibility.Collapsed;
        _devices.IsEnabled = _allowed;
        var activeChain = _chain ?? new ChainConfig(Editor.ChainBypassed, Editor.Effects);
        _playback.Update(guide, _settings, activeChain, _allowed && ready);
        Editor.IsEnabled = _allowed && _settings is not null;
    }

    /// <summary>
    /// Where the sound comes from (a spare cable), the headphones, whether
    /// yap moves the Windows output, and the level after the chain.
    /// </summary>
    private StackPanel DeviceForm(HeadphoneSettings settings, Flyout flyout)
    {
        var body = new StackPanel { Spacing = 12, Width = 300 };
        body.Children.Add(TextStyles.Text("Headphone EQ", TextStyles.BodyStrong));
        body.Children.Add(TextStyles.Text("Windows plays into a spare virtual cable. yap runs that sound through the headphone chain and plays it on your headphones.",
            TextStyles.SecondaryCaption, wrap: true));
        var cables = HeadphoneGuide.Cables(_devicesList);
        var renders = _devicesList.Devices.Where(d => d.Flow == DataFlow.Render).ToList();
        // Cables first: they are what the source should be.
        var sourceChoices = renders.OrderBy(d => cables.Contains(d) ? 0 : 1).ThenBy(d => d.Name)
            .Select(d => new DeviceChoice(d.Id, string.Equals(d.Id, _microphoneOutput, StringComparison.OrdinalIgnoreCase) ? $"{d.Name} (your mic uses it)" : d.Name)).ToList();
        var outputChoices = renders.Where(d => !cables.Contains(d)).OrderBy(d => d.Name).Select(d => new DeviceChoice(d.Id, d.Name)).ToList();
        var source = Picker("Sound from (a spare virtual cable)", sourceChoices, HeadphoneGuide.SuggestSource(settings, _devicesList, _microphoneOutput), settings.SourceDeviceName);
        var output = Picker("Your headphones", outputChoices, HeadphoneGuide.SuggestHeadphones(settings, _devicesList), settings.OutputDeviceName);
        AutomationProperties.SetAutomationId(source, "HeadphoneSource");
        AutomationProperties.SetAutomationId(output, "HeadphoneOutput");
        body.Children.Add(source);
        if (cables.Count == 0)
        {
            var missing = new StackPanel { Spacing = 0 };
            missing.Children.Add(TextStyles.Text("No virtual cable is installed. Install one, then come back here.", TextStyles.SecondaryCaption, wrap: true));
            missing.Children.Add(new HyperlinkButton { Content = "Get VB-CABLE (free)", NavigateUri = new("https://vb-audio.com/Cable/"), Padding = new(0, 4, 0, 4) });
            body.Children.Add(missing);
        }
        body.Children.Add(output);
        var windows = renders.FirstOrDefault(d => d.IsDefault)?.Name ?? "your current output";
        var route = new CheckBox { Content = "Play all Windows sound through it", IsChecked = settings.RouteWindowsOutput || settings.SourceDeviceId is null };
        AutomationProperties.SetAutomationId(route, "HeadphoneRouteWindows");
        var routeNote = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
        routeNote.Margin = new(28, -8, 0, 0);
        body.Children.Add(route);
        body.Children.Add(routeNote);
        var gain = new NumberBox
        {
            Header = "Volume after the chain (dB)", Minimum = -60, Maximum = 24, Value = settings.GainDb,
            SpinButtonPlacementMode = NumberBoxSpinButtonPlacementMode.Compact,
        };
        AutomationProperties.SetAutomationId(gain, "HeadphoneGain");
        body.Children.Add(gain);
        var problem = TextStyles.Text("", TextStyles.Caption, wrap: true);
        problem.Foreground = new SolidColorBrush(ProblemColor);
        body.Children.Add(problem);
        var apply = new Button
        {
            Content = settings.Enabled ? "Save" : "Turn on",
            HorizontalAlignment = HorizontalAlignment.Right,
            CornerRadius = new(8),
            BorderThickness = new(0),
            Style = TextStyles.Get("AccentButtonStyle"),
        };
        AutomationProperties.SetAutomationId(apply, "ApplyHeadphoneRouting");
        body.Children.Add(apply);

        void Check()
        {
            var sourceId = (source.SelectedItem as DeviceChoice)?.Id;
            var cable = (source.SelectedItem as DeviceChoice)?.Name ?? "the cable";
            routeNote.Text = route.IsChecked == true
                ? $"While this is on, {cable} is the Windows output. Turning it off puts {windows} back."
                : $"Only apps you set to play to {cable} go through the chain.";
            var text = HeadphoneGuide.Problem(sourceId, (output.SelectedItem as DeviceChoice)?.Id, _microphoneOutput);
            problem.Text = text ?? string.Empty;
            problem.Visibility = text is null ? Visibility.Collapsed : Visibility.Visible;
            apply.IsEnabled = text is null;
        }
        source.SelectionChanged += (_, _) => Check();
        output.SelectionChanged += (_, _) => Check();
        route.Checked += (_, _) => Check();
        route.Unchecked += (_, _) => Check();
        Check();
        apply.Click += (_, _) =>
        {
            var configuration = new HeadphoneConfiguration(true, (source.SelectedItem as DeviceChoice)?.Id,
                (output.SelectedItem as DeviceChoice)?.Id, double.IsFinite(gain.Value) ? (float)gain.Value : settings.GainDb,
                route.IsChecked == true);
            flyout.Hide();
            _configure(configuration);
        };
        return body;
    }

    private static ComboBox Picker(string label, List<DeviceChoice> choices, string? id, string? savedName)
    {
        if (id is not null && choices.All(d => d.Id != id)) { choices.Add(new(id, AudioNotices.Unavailable(savedName))); }
        return new ComboBox
        {
            Header = label, HorizontalAlignment = HorizontalAlignment.Stretch,
            PlaceholderText = "Choose a device", DisplayMemberPath = nameof(DeviceChoice.Name), ItemsSource = choices,
            SelectedItem = choices.FirstOrDefault(d => d.Id == id),
        };
    }
}
