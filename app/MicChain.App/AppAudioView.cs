using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Media;
using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// The apps in one app group, for the mixer's inspector: each app's icon, name, status and switch,
/// its own volume, and "+ Add an app" for apps playing sound that are not in the group yet. Call
/// apps are marked, as sharing one sends your listeners back to themselves. The engine follows
/// each shared app when it restarts. Per-app volume comes before the group's level and mixes.
/// </summary>
internal sealed class AppAudioView : UserControl
{
    private readonly IMixerHost _host;
    private readonly ResourceDictionary _theme;
    private bool _focusWhenLoaded;
    private IReadOnlyList<AppAudioInfo> _apps = [];
    public event Action<IReadOnlyList<AppAudioInfo>>? SelectionChanged;
    public FrameworkElement SpeakerSettings => _outputPanel;
    private readonly StackPanel _rows = new() { Spacing = 2 };
    private readonly TextBlock _empty = TextStyles.Text("No apps in this group yet.", TextStyles.SecondaryCaption, wrap: true);
    private readonly TextBlock _note = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly Button _add = new() { Content = "+ Add an app", HorizontalAlignment = HorizontalAlignment.Stretch, Height = 32, CornerRadius = new(8) };
    private readonly Flyout _picker = new() { Placement = FlyoutPlacementMode.BottomEdgeAlignedLeft };
    private readonly StackPanel _pickerList = new() { Spacing = 2, Width = 280 };
    private readonly DispatcherTimer _poll = new() { Interval = TimeSpan.FromMilliseconds(700) };
    private readonly Dictionary<string, Row> _byExe = [];
    private bool _active, _busy, _showing;
    /// <summary>Changes sent and not yet answered; until then a refresh leaves the switches alone.</summary>
    private int _sending;
    private string? _shown;
    private string _group = "apps";
    /// <summary>Groups and mixes come from the same snapshot as the level controls.</summary>
    private IReadOnlyList<ChannelInfo> _groups = [];
    /// <summary>The user's mixes (engines with "mixes.user.v1"): their outputs can't be the quiet output.</summary>
    private IReadOnlyList<UserMixInfo> _mixes = [];
    /// <summary>Taking apps off the speakers: its setting, and what the quiet output can be.</summary>
    private readonly StackPanel _outputPanel = new() { Spacing = 8, Visibility = Visibility.Collapsed };
    private readonly ToggleSwitch _outputSwitch = new() { OnContent = null, OffContent = null, MinWidth = 0, Margin = new(0, 0, -12, 0), VerticalAlignment = VerticalAlignment.Center };
    private readonly ComboBox _outputDevice = new() { MinWidth = 0, HorizontalAlignment = HorizontalAlignment.Stretch, DisplayMemberPath = nameof(QuietChoice.Name), PlaceholderText = "Choose an output" };
    private readonly StackPanel _outputDeviceRow = new() { Spacing = 4 };
    private readonly TextBlock _outputText = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private AppOutputState? _output;
    private DeviceList _devices = new([]);
    private AudioState? _state;

    private sealed class Row
    {
        public required Grid Root;
        public required TextBlock Name;
        public required TextBlock Status;
        public readonly DispatcherTimer GainSend = new() { Interval = TimeSpan.FromMilliseconds(150) };
        public required Slider Gain;
        public required TextBlock GainText;
        public required Grid Volume;
        public required ToggleSwitch Switch;
        public required ToggleButton Speakers;
        public required Button More;
        public required Grid Icon;
        public string? IconPath;
        public required AppAudioInfo App;
    }

    public AppAudioView(IMixerHost host, ResourceDictionary theme)
    {
        _host = host;
        _theme = theme;
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        VerticalContentAlignment = VerticalAlignment.Stretch;
        AutomationProperties.SetAutomationId(_add, "AddAppToGroup");
        ToolTipService.SetToolTip(_add, "Share an app that is playing sound, such as music or a game");
        _picker.Content = new ScrollViewer { Content = _pickerList, MaxHeight = 360, HorizontalScrollMode = ScrollMode.Disabled };
        _picker.Opening += (_, _) => FillPicker();
        _add.Flyout = _picker;
        BuildOutputPanel();
        var title = new TextBlock { Text = "APPS IN THIS GROUP", Style = MixerTheme.Style(theme, "MicroLabelStyle") };
        Content = new StackPanel { Spacing = 8, Children = { title, _note, _rows, _empty, _add } };
        _poll.Tick += async (_, _) => await RefreshAsync();
        Unloaded += (_, _) => _poll.Stop();
        ShowApps([]);
    }

    /// <summary>The group whose apps show; the default group also has apps without one.</summary>
    public string Group
    {
        get => _group;
        set
        {
            if (_group == value) { return; }
            _group = value;
            foreach (var row in _byExe.Values) { Update(row, row.App); }
            UpdateEmpty();
        }
    }

    private bool InGroup(AppAudioInfo app) => app.Enabled && (app.Group ?? "apps") == _group;

    /// <summary>Opens the list of apps that can join this group.</summary>
    public void OpenAdd()
    {
        if (!_add.IsLoaded) { _focusWhenLoaded = true; return; }
        _picker.ShowAt(_add);
    }

    public void RevealApps() => OpenAdd();

    public void ShowChannels(ChannelList list)
    {
        _mixes = list.Mixes ?? [];
        var groups = list.Channels.Where(c => c.Kind == ChannelKind.Apps).ToList();
        if (_groups.Count == groups.Count && _groups.Zip(groups).All(pair =>
            pair.First.Id == pair.Second.Id && pair.First.Name == pair.Second.Name)) { return; }
        _groups = groups;
        foreach (var row in _byExe.Values) { Update(row, row.App); }
    }

    /// <summary>The setting that takes marked apps off the speakers, with what it trades.</summary>
    private void BuildOutputPanel()
    {
        var title = TextStyles.Text("Hide from my speakers", TextStyles.Body, wrap: true);
        var sub = TextStyles.Text("Others hear these apps; you don't.", TextStyles.SecondaryCaption, wrap: true);
        AutomationProperties.SetName(_outputSwitch, "Hide shared apps from my speakers");
        AutomationProperties.SetAutomationId(_outputSwitch, "HideFromSpeakers");
        var text = new StackPanel { Children = { title, sub }, VerticalAlignment = VerticalAlignment.Center };
        var header = new Grid { ColumnSpacing = 12 };
        header.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        header.Children.Add(text);
        header.Children.Add(_outputSwitch); Grid.SetColumn(_outputSwitch, 1);
        var label = new TextBlock { Text = "SEND THEM TO", Style = MixerTheme.Style(_theme, "MicroLabelStyle") };
        AutomationProperties.SetName(_outputDevice, "Output you don't listen to");
        ToolTipService.SetToolTip(_outputDevice, "An output nobody listens to, such as a spare virtual cable. Outputs you hear aren't listed.");
        _outputDeviceRow.Children.Add(label);
        _outputDeviceRow.Children.Add(_outputDevice);
        _outputPanel.Children.Add(new Border { Height = 1, Style = MixerTheme.Style(_theme, "MeterTrackStyle"), Margin = new(0, 6, 0, 6) });
        _outputPanel.Children.Add(header);
        _outputPanel.Children.Add(_outputDeviceRow);
        _outputPanel.Children.Add(_outputText);
        _outputSwitch.Toggled += async (_, _) =>
        {
            if (_showing || _output is null || _outputSwitch.IsOn == _output.Enabled) { return; }
            await SetOutputAsync(new AppOutputPatch(Enabled: _outputSwitch.IsOn));
        };
        _outputDevice.SelectionChanged += async (_, _) =>
        {
            if (_showing || _output is null || _outputDevice.SelectedItem is not QuietChoice chosen
                || string.Equals(chosen.Id, _output.DeviceId, StringComparison.OrdinalIgnoreCase)) { return; }
            await SetOutputAsync(new AppOutputPatch(DeviceId: chosen.Id, DeviceName: chosen.Name));
        };
    }

    /// <summary>The playback devices, for the quiet output's list.</summary>
    public void ShowDevices(DeviceList devices)
    {
        _devices = devices;
        ShowOutput();
    }

    /// <summary>The audio state: the outputs yap plays to are left out of the quiet output's list.</summary>
    public void ShowState(AudioState? state)
    {
        _state = state;
        ShowOutput();
    }

    public bool ShowSpeakerSettings
    {
        get => _showSpeakerSettings;
        set { _showSpeakerSettings = value; ShowOutput(); }
    }
    private bool _showSpeakerSettings;

    private void ShowOutput()
    {
        if (!_showSpeakerSettings) { return; }
        if (_output is not { } output)
        {
            _outputPanel.Visibility = Visibility.Collapsed;
            return;
        }
        _outputPanel.Visibility = Visibility.Visible;
        var choices = QuietOutput.Choices(_devices.Devices, _state, output, _mixes);
        var key = string.Join('|', choices.Select(c => c.Id + c.Name));
        _showing = true;
        try
        {
            if (_outputSwitch.IsOn != output.Enabled) { _outputSwitch.IsOn = output.Enabled; }
            if (_outputDevice.Tag as string != key) { _outputDevice.Tag = key; _outputDevice.ItemsSource = choices; }
            var chosen = _outputDevice.Items.OfType<QuietChoice>().FirstOrDefault(c => string.Equals(c.Id, output.DeviceId, StringComparison.OrdinalIgnoreCase));
            if (!ReferenceEquals(_outputDevice.SelectedItem, chosen)) { _outputDevice.SelectedItem = chosen; }
        }
        finally { _showing = false; }
        _outputSwitch.IsEnabled = output.Available || output.Enabled;
        _outputDeviceRow.Visibility = output.Enabled ? Visibility.Visible : Visibility.Collapsed;
        _outputText.Text = QuietOutput.Summary(output);
        _outputText.Visibility = _outputText.Text.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    private async Task SetOutputAsync(AppOutputPatch patch)
    {
        if (_host.Engine is not { } engine) { return; }
        _sending++;
        try
        {
            var list = await engine.SetAppOutputAsync(patch, _host.Lifetime);
            _sending--;
            _output = list.Output;
            ShowApps(list.Apps);
            ShowOutput();
            if (patch.Enabled == false) { _host.ShowMessage("Apps go back to your speakers."); }
        }
        catch (EngineException error) { _sending--; _host.ShowMessage(error.Message); await RefreshAsync(); }
        catch (Exception e) when (e is IOException or OperationCanceledException or ObjectDisposedException) { _sending--; }
    }

    /// <summary>Polls while the page shows, so new apps and levels appear.</summary>
    public bool Active
    {
        get => _active;
        set
        {
            if (_active == value) { return; }
            _active = value;
            if (value) { _ = RefreshAsync(); _poll.Start(); }
            else { _focusWhenLoaded = false; _poll.Stop(); }
        }
    }

    private async Task RefreshAsync()
    {
        if (_busy) { return; }
        if (_host.Engine is not { } engine)
        {
            ShowApps([], "Connect to the audio engine to share apps.");
            return;
        }
        if (engine.Info.Capabilities?.Contains("apps.audio.v1") != true)
        {
            ShowApps([], "This audio engine can't share apps. Restart yap to update it.");
            return;
        }
        _busy = true;
        try
        {
            var list = await engine.GetAppAudioAsync(_host.Lifetime);
            if (_sending != 0 || _host.Engine != engine) { return; }
            _output = list.Output;
            ShowApps(list.Apps);
            ShowOutput();
        }
        catch (Exception e) when (e is EngineException or IOException or OperationCanceledException or ObjectDisposedException) { }
        finally
        {
            _busy = false;
            if (_focusWhenLoaded && _add.IsLoaded) { _focusWhenLoaded = false; OpenAdd(); }
        }
    }

    private void ShowApps(IReadOnlyList<AppAudioInfo> apps, string? problem = null)
    {
        _note.Text = problem ?? string.Empty;
        _note.Visibility = problem is null ? Visibility.Collapsed : Visibility.Visible;
        _add.IsEnabled = problem is null;
        var key = problem is null ? string.Join('|', apps.Select(app => app.Exe)) : null;
        var changed = key != _shown || !apps.Zip(_apps).All(pair =>
            pair.First.Enabled == pair.Second.Enabled && pair.First.Group == pair.Second.Group && pair.First.Name == pair.Second.Name);
        _apps = apps;
        if (key != _shown)
        {
            _shown = key;
            // Keep the existing controls (and pending volume edits) when another app starts.
            var previous = new Dictionary<string, Row>(_byExe);
            _byExe.Clear();
            _rows.Children.Clear();
            foreach (var app in apps)
            {
                var row = previous.GetValueOrDefault(app.Exe) ?? BuildRow(app);
                _byExe[app.Exe] = row;
                _rows.Children.Add(row.Root);
            }
        }
        foreach (var app in apps)
        {
            if (_byExe.TryGetValue(app.Exe, out var row)) { Update(row, app); }
        }
        UpdateEmpty();
        if (changed) { SelectionChanged?.Invoke(apps); }
        if (_picker.IsOpen && changed) { FillPicker(); }
    }

    private void UpdateEmpty() =>
        _empty.Visibility = _note.Visibility == Visibility.Collapsed && !_apps.Any(InGroup) ? Visibility.Visible : Visibility.Collapsed;

    /// <summary>The apps that can join: playing or shared elsewhere, call apps marked.</summary>
    private void FillPicker()
    {
        _pickerList.Children.Clear();
        _pickerList.Children.Add(new TextBlock { Text = "ADD AN APP", Style = MixerTheme.Style(_theme, "MicroLabelStyle"), Margin = new(8, 0, 0, 6) });
        var candidates = _apps.Where(app => !InGroup(app)).OrderByDescending(app => app.Active).ThenBy(app => app.Name, StringComparer.CurrentCultureIgnoreCase).ToList();
        if (candidates.Count == 0)
        {
            _pickerList.Children.Add(TextStyles.Text("No other app is playing sound. Play something in an app, such as Spotify, a browser or a game, and it shows here.", TextStyles.SecondaryCaption, wrap: true));
            return;
        }
        foreach (var app in candidates)
        {
            var choice = app;
            var icon = new Grid { Width = 24, Height = 24, VerticalAlignment = VerticalAlignment.Center };
            icon.Children.Add(new FontIcon { Glyph = "\uE7F4", FontSize = 16, Style = TextStyles.Get("TertiaryIconStyle") });
            if (app.Path is { Length: > 0 } path) { _ = ShowIconAsync(icon, path, 24); }
            var name = TextStyles.Text(app.Name, TextStyles.Body);
            var call = ChannelStrips.IsCallApp(app.Exe);
            var where = app.Enabled ? $"In {_groups.FirstOrDefault(g => g.Id == (app.Group ?? "apps"))?.Name ?? "another group"}" : QuietOutput.Status(app, _output);
            var status = call
                ? new TextBlock { Text = ChannelStrips.CallAppWarning, Style = MixerTheme.Style(_theme, "WarmTextStyle") }
                : TextStyles.Text(where, TextStyles.SecondaryCaption);
            var text = new StackPanel { Children = { name, status }, VerticalAlignment = VerticalAlignment.Center };
            var grid = new Grid { ColumnSpacing = 10 };
            grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            grid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            grid.Children.Add(icon);
            grid.Children.Add(text); Grid.SetColumn(text, 1);
            var button = new Button
            {
                Content = grid, Style = TextStyles.Get("QuietButtonStyle"), Padding = new(8, 6, 8, 6),
                HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch,
            };
            AutomationProperties.SetName(button, call ? $"Add {app.Name}. {ChannelStrips.CallAppWarning}" : $"Add {app.Name}");
            button.Click += async (_, _) =>
            {
                _picker.Hide();
                await SetAsync(choice, choice.Enabled ? null : true, null, _group);
            };
            _pickerList.Children.Add(button);
        }
    }

    private Row BuildRow(AppAudioInfo app)
    {
        // The app's own icon, or a plain app glyph until it loads or when it can't be read.
        var icon = new Grid { Width = 28, Height = 28, VerticalAlignment = VerticalAlignment.Center };
        icon.Children.Add(new FontIcon { Glyph = "\uE7F4", FontSize = 18, Style = TextStyles.Get("TertiaryIconStyle") });
        var name = TextStyles.Text(app.Name, TextStyles.BodyStrong);
        name.FontSize = 13;
        var status = TextStyles.Text("", TextStyles.SecondaryCaption);
        var text = new StackPanel { Spacing = 0, VerticalAlignment = VerticalAlignment.Center, Children = { name, status } };
        ToolTipService.SetToolTip(text, app.Exe);
        var gain = new Slider { Minimum = 0, Maximum = 200, StepFrequency = 1, SmallChange = 1, LargeChange = 10, IsThumbToolTipEnabled = false, VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(gain, $"{app.Name} volume");
        ToolTipService.SetToolTip(gain, "Its own volume, before the group's levels. Double-click for 100%.");
        var gainText = new TextBlock { Text = "100", Style = MixerTheme.Style(_theme, "ReadoutTextStyle"), Width = 30, TextAlignment = TextAlignment.Right, VerticalAlignment = VerticalAlignment.Center };
        var toggle = new ToggleSwitch { OnContent = null, OffContent = null, MinWidth = 0, Margin = new(0, 0, -12, 0), VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(toggle, $"Share {app.Name}");
        // Takes the app off the speakers while it is shared, when that setting is on.
        var speakers = new ToggleButton
        {
            Width = 28, Height = 28, Padding = new(0), CornerRadius = new(6), VerticalAlignment = VerticalAlignment.Center,
            Content = new FontIcon { Glyph = "\uE74F", FontSize = 12 }, Visibility = Visibility.Collapsed,
        };
        AutomationProperties.SetName(speakers, $"Take {app.Name} off your speakers");
        ToolTipService.SetToolTip(speakers, "Off your speakers: others hear it, you don't");
        var more = new Button { Width = 28, Height = 28, Padding = new(0), Style = TextStyles.Get("QuietButtonStyle"), Content = new FontIcon { Glyph = "\uE712", FontSize = 12 }, VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(more, $"More for {app.Name}");
        ToolTipService.SetToolTip(more, "Move to another group");
        var grid = new Grid { ColumnSpacing = 8, RowSpacing = 2, Padding = new(0, 6, 0, 6) };
        grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        grid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        grid.Children.Add(icon);
        grid.Children.Add(text); Grid.SetColumn(text, 1);
        grid.Children.Add(speakers); Grid.SetColumn(speakers, 2);
        grid.Children.Add(more); Grid.SetColumn(more, 3);
        grid.Children.Add(toggle); Grid.SetColumn(toggle, 4);
        var volume = new Grid { ColumnSpacing = 8 };
        volume.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        volume.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        volume.Children.Add(gain);
        volume.Children.Add(gainText); Grid.SetColumn(gainText, 1);
        grid.Children.Add(volume); Grid.SetRow(volume, 1); Grid.SetColumn(volume, 1); Grid.SetColumnSpan(volume, 4);
        var row = new Row { Root = grid, Name = name, Status = status, Gain = gain, GainText = gainText, Volume = volume, Switch = toggle, Speakers = speakers, More = more, Icon = icon, App = app };
        var menu = new MenuFlyout { Placement = FlyoutPlacementMode.BottomEdgeAlignedRight };
        menu.Opening += (_, _) =>
        {
            menu.Items.Clear();
            var current = row.App.Group ?? "apps";
            foreach (var group in _groups.Where(g => g.Id != current))
            {
                var target = group;
                var item = new MenuFlyoutItem { Text = $"Move to {group.Name}", Icon = new FontIcon { Glyph = "\uE8DE" } };
                item.Click += async (_, _) => await SetAsync(row.App, null, null, target.Id);
                menu.Items.Add(item);
            }
            if (menu.Items.Count == 0) { menu.Items.Add(new MenuFlyoutItem { Text = "No other app group. Add one with + Add source.", IsEnabled = false }); }
        };
        more.Flyout = menu;
        speakers.Click += async (_, _) =>
        {
            var off = speakers.IsChecked == true;
            if (off == row.App.OffSpeakers) { return; }
            await SetAsync(row.App, null, null, offSpeakers: off);
        };
        // Toggled is raised after IsOn changes, even when a refresh changed it:
        // only a switch that differs from what the engine said is the user's.
        toggle.Toggled += async (_, _) =>
        {
            if (_showing || toggle.IsOn == row.App.Enabled) { return; }
            await SetAsync(row.App, toggle.IsOn, null, toggle.IsOn ? _group : null);
        };
        gain.ValueChanged += (_, e) =>
        {
            gainText.Text = $"{e.NewValue:0}";
            if (_showing) { return; }
            // Sent once the slider rests, not on every step.
            row.GainSend.Stop(); row.GainSend.Start();
        };
        row.GainSend.Tick += async (_, _) => { row.GainSend.Stop(); await SetAsync(row.App, null, row.Gain.Value / 100); };
        gain.DoubleTapped += (_, _) => gain.Value = 100;
        return row;
    }

    private void Update(Row row, AppAudioInfo app)
    {
        if (row.App.Name != app.Name)
        {
            row.Name.Text = app.Name;
            AutomationProperties.SetName(row.Switch, $"Share {app.Name}");
            AutomationProperties.SetName(row.Gain, $"{app.Name} volume");
            AutomationProperties.SetName(row.Speakers, $"Take {app.Name} off your speakers");
        }
        row.App = app;
        // A row shows while its app is in this group, and stays while its switch was just turned off.
        row.Root.Visibility = InGroup(app) || (row.Switch.IsOn && _sending > 0) ? Visibility.Visible : Visibility.Collapsed;
        if (row.Root.Visibility == Visibility.Collapsed) { return; }
        if (app.Path is { Length: > 0 } path && row.IconPath is null)
        {
            row.IconPath = path;
            _ = ShowIconAsync(row.Icon, path, 28);
        }
        _showing = true;
        try
        {
            if (_sending == 0 && row.Switch.IsOn != app.Enabled) { row.Switch.IsOn = app.Enabled; }
            if (_sending == 0 && row.Speakers.IsChecked != app.OffSpeakers) { row.Speakers.IsChecked = app.OffSpeakers; }
            var percent = Math.Round(app.Gain * 100);
            if (row.Gain.FocusState == FocusState.Unfocused && Math.Abs(row.Gain.Value - percent) >= 1 && !row.GainSend.IsEnabled) { row.Gain.Value = percent; }
            row.GainText.Text = $"{row.Gain.Value:0}";
        }
        finally { _showing = false; }
        row.Volume.Visibility = app.Enabled ? Visibility.Visible : Visibility.Collapsed;
        row.Speakers.Visibility = QuietOutput.ShowsButton(app, _output) ? Visibility.Visible : Visibility.Collapsed;
        row.More.Visibility = _groups.Count > 1 ? Visibility.Visible : Visibility.Collapsed;
        var call = ChannelStrips.IsCallApp(app.Exe);
        var status = call ? ChannelStrips.CallAppWarning : QuietOutput.Status(app, _output);
        if (row.Status.Text != status)
        {
            row.Status.Text = status;
            row.Status.Style = call ? MixerTheme.Style(_theme, "WarmTextStyle") : TextStyles.Get(TextStyles.SecondaryCaption);
            ToolTipService.SetToolTip(row.Status, call ? $"{status}: {app.Name} already hears you, so sharing it plays your listeners back to them." : status);
        }
        row.Root.Opacity = app.Running || app.Enabled ? 1 : 0.6;
    }

    private static async Task ShowIconAsync(Grid holder, string path, double size)
    {
        // Twice the size, drawn at size, stays sharp at 200% scale.
        if (await AppIcons.LoadAsync(path, (int)(size * 2)) is not { } source) { return; }
        holder.Children.Clear();
        holder.Children.Add(new Image { Source = source, Width = size, Height = size, Stretch = Stretch.Uniform });
    }

    private async Task SetAsync(AppAudioInfo app, bool? enabled, double? gain, string? group = null, bool? offSpeakers = null)
    {
        if (_host.Engine is not { } engine) { return; }
        _sending++;
        try
        {
            var list = await engine.SetAppAudioAsync(app.Exe, app.Name, enabled, gain, _host.Lifetime, group, offSpeakers);
            _sending--;
            if (list.Output is not null) { _output = list.Output; }
            ShowApps(list.Apps);
            ShowOutput();
            if (offSpeakers == true) { _host.ShowMessage($"{app.Name} leaves your speakers while it's shared."); }
            else if (offSpeakers == false) { _host.ShowMessage($"{app.Name} plays on your speakers again."); }
            else if (enabled == true) { _host.ShowMessage($"{app.Name} is shared while it plays."); }
            else if (enabled == false) { _host.ShowMessage($"{app.Name} is no longer shared."); }
            else if (group is not null) { _host.ShowMessage($"{app.Name} plays through {_groups.FirstOrDefault(g => g.Id == group)?.Name ?? "its new group"}."); }
        }
        catch (EngineException error) { _sending--; _host.ShowMessage(error.Message); await RefreshAsync(); }
        catch (Exception e) when (e is IOException or OperationCanceledException or ObjectDisposedException) { _sending--; }
    }
}
