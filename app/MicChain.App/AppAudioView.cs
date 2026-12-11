using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// App audio: other apps' sound sent into the mic, such as music or a game
/// for a stream. Each app that plays sound gets a switch and a volume; the
/// engine keeps the choice and follows the app when it restarts. By default it
/// goes to the mic only (the monitor would echo what the user already hears);
/// each group's level in each mix is set on the Channels page.
/// </summary>
internal sealed class AppAudioView : UserControl
{
    private readonly IMixerHost _host;
    private readonly Border _card = TextStyles.Card();
    private readonly StackPanel _rows = new() { Spacing = 4 };
    private readonly ScrollViewer _scroll;
    private readonly TextBlock _note = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly DispatcherTimer _poll = new() { Interval = TimeSpan.FromMilliseconds(700) };
    private readonly Dictionary<string, Row> _byExe = [];
    private readonly Dictionary<string, DispatcherTimer> _gainSends = [];
    private bool _active, _busy, _showing;
    /// <summary>Changes sent and not yet answered; until then a refresh leaves the switches alone.</summary>
    private int _sending;
    private string _shown = string.Empty;
    /// <summary>The app groups (engines with "channels.v1"), refreshed every few polls.</summary>
    private IReadOnlyList<ChannelInfo> _groups = [];
    private int _polls;

    private sealed class Row
    {
        public required Grid Root;
        public required TextBlock Status;
        public required Slider Gain;
        public required TextBlock GainText;
        public required ToggleSwitch Switch;
        public required ComboBox Group;
        public required Border Level;
        public required Border Track;
        public required Grid Icon;
        public string? IconPath;
        public required AppAudioInfo App;
    }

    public AppAudioView(IMixerHost host, Action<MixerPage> choose)
    {
        _host = host;
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        VerticalContentAlignment = VerticalAlignment.Stretch;
        var refresh = new Button { Height = 32, CornerRadius = new(8), Content = MixerPages.Label("", "Refresh") };
        ToolTipService.SetToolTip(refresh, "Look for apps that play sound");
        refresh.Click += async (_, _) => await RefreshAsync();
        var header = MixerPages.Header(MixerPages.Switcher(MixerPage.AppAudio, choose), refresh);
        var intro = TextStyles.Text("Send an app's sound into your mic, such as music or a game for your stream. Listeners hear it; your monitor doesn't unless you turn it up on Channels, so it doesn't echo.", TextStyles.SecondaryCaption, wrap: true);
        var body = new StackPanel { Spacing = 12 };
        body.Children.Add(intro);
        body.Children.Add(_note);
        body.Children.Add(_rows);
        _scroll = new ScrollViewer { Content = body, HorizontalScrollMode = ScrollMode.Disabled, VerticalScrollBarVisibility = ScrollBarVisibility.Auto, Padding = new(0, 0, 4, 0) };
        _card.Child = _scroll;
        var root = new Grid { RowSpacing = 12, Padding = new(0, 12, 0, 0) };
        root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        root.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        root.Children.Add(header);
        root.Children.Add(_card); Grid.SetRow(_card, 1);
        Content = root;
        _poll.Tick += async (_, _) => await RefreshAsync();
        Unloaded += (_, _) => _poll.Stop();
        ShowApps([]);
    }

    /// <summary>Polls while the page shows, so new apps and levels appear.</summary>
    public bool Active
    {
        get => _active;
        set
        {
            _active = value;
            if (value) { _ = RefreshAsync(); _poll.Start(); } else { _poll.Stop(); }
        }
    }

    private async Task RefreshAsync()
    {
        if (_busy) { return; }
        if (_host.Engine is not { } engine)
        {
            ShowApps([], "Connect to the audio engine to send apps into your mic.");
            return;
        }
        if (engine.Info.Capabilities?.Contains("apps.audio.v1") != true)
        {
            ShowApps([], "This audio engine can't send apps into your mic. Restart yap to update it.");
            return;
        }
        _busy = true;
        try
        {
            // Groups change rarely, and only on the Channels page.
            if (engine.Info.Capabilities?.Contains(ChannelStrips.Capability) == true && _polls++ % 5 == 0)
            {
                _groups = (await engine.GetChannelsAsync(_host.Lifetime)).Channels.Where(c => c.Kind == ChannelKind.Apps).ToList();
            }
            ShowApps(await engine.GetAppsAsync(_host.Lifetime));
        }
        catch (Exception e) when (e is EngineException or IOException or OperationCanceledException or ObjectDisposedException) { }
        finally { _busy = false; }
    }

    private void ShowApps(IReadOnlyList<AppAudioInfo> apps, string? problem = null)
    {
        _note.Text = problem ?? string.Empty;
        _note.Visibility = problem is null ? Visibility.Collapsed : Visibility.Visible;
        var key = string.Join('|', apps.Select(app => app.Exe));
        if (key != _shown || apps.Count == 0)
        {
            _shown = key;
            _byExe.Clear();
            _rows.Children.Clear();
            if (apps.Count == 0 && problem is null)
            {
                _rows.Children.Add(MixerPages.Empty("", "No app is playing sound",
                    "Play something in an app, such as Spotify, a browser or a game, and it shows here."));
            }
            foreach (var app in apps)
            {
                var row = BuildRow(app);
                _byExe[app.Exe] = row;
                _rows.Children.Add(row.Root);
            }
        }
        foreach (var app in apps)
        {
            if (_byExe.TryGetValue(app.Exe, out var row)) { Update(row, app); }
        }
    }

    private Row BuildRow(AppAudioInfo app)
    {
        // The app's own icon, or a plain app glyph until it loads or when it can't be read.
        var icon = new Grid { Width = 32, Height = 32, VerticalAlignment = VerticalAlignment.Center };
        icon.Children.Add(new FontIcon { Glyph = "", FontSize = 20, Style = TextStyles.Get("TertiaryIconStyle") });
        var name = TextStyles.Text(app.Name, TextStyles.BodyStrong);
        var status = TextStyles.Text("", TextStyles.SecondaryCaption);
        var text = new StackPanel { Spacing = 0, VerticalAlignment = VerticalAlignment.Center, Children = { name, status } };
        ToolTipService.SetToolTip(text, app.Exe);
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
        ToolTipService.SetToolTip(track, "Its level in your mic");
        var gain = new Slider { Width = 120, Minimum = 0, Maximum = 200, StepFrequency = 1, SmallChange = 5, LargeChange = 10, IsThumbToolTipEnabled = false, VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(gain, $"{app.Name} volume in your mic");
        ToolTipService.SetToolTip(gain, "Its volume in your mic. Double-click for 100%.");
        var gainText = TextStyles.Text("100%", TextStyles.SecondaryCaption);
        gainText.Width = 36;
        gainText.TextAlignment = TextAlignment.Right;
        gainText.VerticalAlignment = VerticalAlignment.Center;
        var toggle = new ToggleSwitch { OnContent = null, OffContent = null, MinWidth = 0, Width = 40, VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(toggle, $"Send {app.Name} into your mic");
        // Which app group (channel) it plays through, when there is more than one.
        var group = new ComboBox { Width = 130, VerticalAlignment = VerticalAlignment.Center, DisplayMemberPath = nameof(ChannelInfo.Name), Visibility = Visibility.Collapsed };
        AutomationProperties.SetName(group, $"{app.Name} app group");
        ToolTipService.SetToolTip(group, "Its channel: a group of apps with its own level, mute and effects (Ctrl+5)");
        var grid = new Grid { ColumnSpacing = 12, Padding = new(8, 8, 8, 8), CornerRadius = new(10) };
        foreach (var width in new[] { GridLength.Auto, new GridLength(1, GridUnitType.Star), GridLength.Auto, GridLength.Auto, GridLength.Auto, GridLength.Auto, GridLength.Auto })
        {
            grid.ColumnDefinitions.Add(new() { Width = width });
        }
        grid.Children.Add(icon);
        grid.Children.Add(text); Grid.SetColumn(text, 1);
        grid.Children.Add(group); Grid.SetColumn(group, 2);
        grid.Children.Add(track); Grid.SetColumn(track, 3);
        grid.Children.Add(gain); Grid.SetColumn(gain, 4);
        grid.Children.Add(gainText); Grid.SetColumn(gainText, 5);
        grid.Children.Add(toggle); Grid.SetColumn(toggle, 6);
        var row = new Row { Root = grid, Status = status, Gain = gain, GainText = gainText, Switch = toggle, Group = group, Level = level, Track = track, Icon = icon, App = app };
        group.SelectionChanged += async (_, _) =>
        {
            if (_showing || group.SelectedItem is not ChannelInfo chosen || chosen.Id == (row.App.Group ?? "apps")) { return; }
            await SetAsync(row.App, null, null, chosen.Id);
        };
        // Toggled is raised after IsOn changes, even when a refresh changed it:
        // only a switch that differs from what the engine said is the user's.
        toggle.Toggled += async (_, _) =>
        {
            if (_showing || toggle.IsOn == row.App.Enabled) { return; }
            await SetAsync(row.App, toggle.IsOn, null);
        };
        gain.ValueChanged += (_, e) =>
        {
            gainText.Text = $"{e.NewValue:0}%";
            if (_showing) { return; }
            // Sent once the slider rests, not on every step.
            if (!_gainSends.TryGetValue(row.App.Exe, out var timer))
            {
                timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(150) };
                timer.Tick += async (_, _) => { timer.Stop(); await SetAsync(row.App, null, row.Gain.Value / 100); };
                _gainSends[row.App.Exe] = timer;
            }
            timer.Stop(); timer.Start();
        };
        gain.DoubleTapped += (_, _) => gain.Value = 100;
        return row;
    }

    private void Update(Row row, AppAudioInfo app)
    {
        row.App = app;
        if (app.Path is { Length: > 0 } path && row.IconPath is null)
        {
            row.IconPath = path;
            _ = ShowIconAsync(row.Icon, path);
        }
        _showing = true;
        try
        {
            if (_sending == 0 && row.Switch.IsOn != app.Enabled) { row.Switch.IsOn = app.Enabled; }
            var percent = Math.Round(app.Gain * 100);
            if (row.Gain.FocusState == FocusState.Unfocused && Math.Abs(row.Gain.Value - percent) >= 1 && _gainSends.GetValueOrDefault(app.Exe)?.IsEnabled != true) { row.Gain.Value = percent; }
        }
        finally { _showing = false; }
        row.GainText.Text = $"{row.Gain.Value:0}%";
        // Volume matters only for an app that goes into the mic.
        var routed = app.Enabled ? Visibility.Visible : Visibility.Collapsed;
        row.Gain.Visibility = row.GainText.Visibility = row.Track.Visibility = routed;
        _showing = true;
        try
        {
            if (!ReferenceEquals(row.Group.ItemsSource, _groups)) { row.Group.ItemsSource = _groups; }
            var chosen = _groups.FirstOrDefault(g => g.Id == (app.Group ?? "apps"));
            if (!ReferenceEquals(row.Group.SelectedItem, chosen)) { row.Group.SelectedItem = chosen; }
        }
        finally { _showing = false; }
        row.Group.Visibility = app.Enabled && _groups.Count > 1 ? Visibility.Visible : Visibility.Collapsed;
        row.Status.Text = app switch
        {
            { Error: { Length: > 0 } error } => error,
            { Enabled: true, Capturing: true } => "In your mic",
            { Enabled: true, Running: false } => "Not running · joins your mic when it starts",
            { Enabled: true } => "Waiting for audio to start",
            { Active: true } => "Playing",
            { Running: true } => "Quiet",
            _ => "Not running",
        };
        row.Root.Opacity = app.Running || app.Enabled ? 1 : 0.6;
        // A rough peak meter in dB, from -48 to 0.
        var db = 20 * Math.Log10(Math.Max(app.Level, 1e-5));
        row.Level.Width = app.Capturing ? Math.Clamp((db + 48) / 48, 0, 1) * 48 : 0;
    }

    private static async Task ShowIconAsync(Grid holder, string path)
    {
        // 64 px, drawn at 32, stays sharp at 200% scale.
        if (await AppIcons.LoadAsync(path, 64) is not { } source) { return; }
        holder.Children.Clear();
        holder.Children.Add(new Image { Source = source, Width = 32, Height = 32, Stretch = Stretch.Uniform });
    }

    private async Task SetAsync(AppAudioInfo app, bool? enabled, double? gain, string? group = null)
    {
        if (_host.Engine is not { } engine) { return; }
        _sending++;
        try
        {
            var apps = await engine.SetAppAsync(app.Exe, app.Name, enabled, gain, _host.Lifetime, group);
            _sending--;
            ShowApps(apps);
            if (enabled == true) { _host.ShowMessage($"{app.Name} goes into your mic while it plays."); }
            else if (enabled == false) { _host.ShowMessage($"{app.Name} no longer goes into your mic."); }
            else if (group is not null) { _host.ShowMessage($"{app.Name} plays through {_groups.FirstOrDefault(g => g.Id == group)?.Name ?? "its new group"}."); }
        }
        catch (EngineException error) { _sending--; _host.ShowMessage(error.Message); await RefreshAsync(); }
        catch (Exception e) when (e is IOException or OperationCanceledException or ObjectDisposedException) { _sending--; }
    }
}
