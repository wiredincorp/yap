using System.Reflection;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace MicChain.App;

/// <summary>
/// Background updates: a "Restart to update" button in the title bar once a
/// new version is downloaded and verified, a status line and "Check now" in
/// About, and a silent install when yap quits (see AppUpdater).
/// </summary>
public sealed partial class MainWindow
{
    private static readonly HttpClient UpdateHttp = CreateUpdateHttp();
    private AppUpdater? _updater;
    private readonly DispatcherTimer _updateTimer = new() { Interval = TimeSpan.FromHours(6) };
    private bool _relaunchAfterUpdate;

    private static HttpClient CreateUpdateHttp()
    {
        var http = new HttpClient { Timeout = TimeSpan.FromMinutes(15) };
        // GitHub's API rejects requests without a User-Agent. A generic one: nothing about the user.
        http.DefaultRequestHeaders.UserAgent.ParseAdd($"yap-updater/{AppVersionText}");
        return http;
    }

    /// <summary>The running version, with any pre-release suffix and without build metadata.</summary>
    private static string AppVersionText => typeof(App).Assembly
        .GetCustomAttribute<AssemblyInformationalVersionAttribute>()?.InformationalVersion.Split('+')[0]
        ?? typeof(App).Assembly.GetName().Version?.ToString(3) ?? "0.0.0";

    private void StartUpdates()
    {
        AutoUpdateChoice.IsChecked = _preferences.AutoUpdate;
        if (!AppVersion.TryParse(AppVersionText, out var current)) { ShowUpdateState(); return; }
        var channel = UpdateChannels.Resolve(_preferences.UpdateChannel, current);
        _updater = new AppUpdater(current, AppContext.BaseDirectory, UpdateHttp, AppUpdater.DefaultUpdatesDirectory, channel);
        UpdateChannelChoice.SelectedIndex = channel == UpdateChannel.PreRelease ? 1 : 0;
        _updater.Changed += (_, _) => DispatcherQueue.TryEnqueue(ShowUpdateState);
        _updateTimer.Tick += (_, _) => { if (_preferences.AutoUpdate) { _ = _updater.CheckAsync(_lifetime.Token); } };
        _updateTimer.Start();
        ShowUpdateState();
        // Shortly after start, so the first check never competes with the engine starting up.
        if (_preferences.AutoUpdate) { _ = FirstCheckAsync(); }
    }

    /// <summary>Waits on the UI thread, so the check and its Changed events stay there.</summary>
    private async Task FirstCheckAsync()
    {
        try { await Task.Delay(TimeSpan.FromSeconds(10), _lifetime.Token); }
        catch (OperationCanceledException) { return; }
        if (!_closed && _preferences.AutoUpdate && _updater is { } updater) { await updater.CheckAsync(_lifetime.Token); }
    }

    private void ShowUpdateState()
    {
        var stage = _updater?.Stage ?? UpdateStage.NotInstalled;
        var ready = stage == UpdateStage.Ready;
        UpdateButton.Visibility = ready ? Visibility.Visible : Visibility.Collapsed;
        if (ready)
        {
            var text = $"yap {_updater!.Available!.Version} is ready. Restart to install it.";
            ToolTipService.SetToolTip(UpdateButton, text);
            Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(UpdateButton, $"Restart to update to yap {_updater.Available.Version}");
            AnnounceUpdateReady(_updater.Available.Version.ToString());
        }
        UpdateStatus.Text = stage switch
        {
            UpdateStage.Checking => "Checking for updates…",
            UpdateStage.Downloading => $"Downloading {_updater!.Available!.Version}…",
            UpdateStage.Ready => $"{_updater!.Available!.Version} ready: restart to update",
            UpdateStage.UpToDate => WaitingForStable ? "No newer stable release yet" : "Up to date",
            UpdateStage.Failed => "Couldn't check for updates",
            UpdateStage.NotInstalled => "Updates apply to installed copies",
            _ => _preferences.AutoUpdate ? "" : "Automatic updates are off",
        };
        if (stage == UpdateStage.Failed && _updater?.Error is { } error) { ToolTipService.SetToolTip(UpdateStatus, error); }
        UpdatePanel.Visibility = stage == UpdateStage.NotInstalled ? Visibility.Collapsed : Visibility.Visible;
        CheckUpdatesButton.Visibility = stage is UpdateStage.Idle or UpdateStage.UpToDate or UpdateStage.Failed ? Visibility.Visible : Visibility.Collapsed;
        AutoUpdateChoice.Visibility = UpdateChannelRow.Visibility = stage == UpdateStage.NotInstalled ? Visibility.Collapsed : Visibility.Visible;
        QueueTitleBarRegions();
    }

    private void OnCheckUpdatesClicked(object sender, RoutedEventArgs e)
    {
        if (_updater is { } updater) { _ = updater.CheckAsync(_lifetime.Token); }
    }

    /// <summary>
    /// "Check for updates" in the yap menu. It says what is happening on the
    /// right while a check or download runs, and becomes "Restart to update"
    /// once an update is ready.
    /// </summary>
    private MenuFlyoutItem UpdateMenuItem()
    {
        var stage = _updater?.Stage ?? UpdateStage.NotInstalled;
        var item = new MenuFlyoutItem { Text = "Check for updates", Icon = new FontIcon { Glyph = "" } };
        switch (stage)
        {
            case UpdateStage.Ready:
                item.Text = "Restart to update";
                item.KeyboardAcceleratorTextOverride = _updater!.Available!.Version.ToString();
                item.Click += (_, _) => OnRestartToUpdateClicked(this, new RoutedEventArgs());
                break;
            case UpdateStage.Checking or UpdateStage.Downloading:
                item.Text = stage == UpdateStage.Checking ? "Checking for updates…" : "Downloading update…";
                item.IsEnabled = false;
                break;
            case UpdateStage.NotInstalled:
                // A copy run from a build folder has nothing to update.
                item.IsEnabled = false;
                item.KeyboardAcceleratorTextOverride = "Installed copies only";
                break;
            default:
                if (stage == UpdateStage.UpToDate) { item.KeyboardAcceleratorTextOverride = "Up to date"; }
                item.Click += async (_, _) => await CheckFromMenuAsync();
                break;
        }
        return item;
    }

    private async Task CheckFromMenuAsync()
    {
        if (_updater is not { } updater) { return; }
        // "Checking…", then the answer in its place.
        const string key = "update-check";
        ShowToast(new Toast(ToastSeverity.Info, "Checking for updates…") { Key = key, Windows = false });
        await updater.CheckAsync(_lifetime.Token);
        if (_closed) { return; }
        Toast? answer = updater.Stage switch
        {
            UpdateStage.UpToDate when WaitingForStable => new(ToastSeverity.Info, $"yap {updater.Current} is a pre-release, and no newer stable release is out yet."),
            UpdateStage.UpToDate => new(ToastSeverity.Success, $"yap {updater.Current} is up to date."),
            UpdateStage.Failed => new(ToastSeverity.Warning, "Couldn't check for updates.", "Check your connection and try again."),
            UpdateStage.NotInstalled => new(ToastSeverity.Info, "Updates apply to installed copies of yap.", "This copy runs from a build folder."),
            _ => null,
        };
        // A ready update has its own notification, with Restart (AnnounceUpdateReady).
        if (answer is null) { _toasts?.DismissWhere(t => t.Key == key); }
        else { ShowToast(answer with { Key = key, Windows = false }); }
    }

    private void OnAutoUpdateClicked(object sender, RoutedEventArgs e)
    {
        _preferences = _preferences with { AutoUpdate = AutoUpdateChoice.IsChecked == true };
        SavePreferences();
        if (_preferences.AutoUpdate && _updater is { } updater) { _ = updater.CheckAsync(_lifetime.Token); }
        else { ShowUpdateState(); }
    }

    /// <summary>A pre-release build on the stable channel: it stays put until a newer stable release exists.</summary>
    private bool WaitingForStable => _updater is { Channel: UpdateChannel.Stable, Current.IsPreRelease: true };

    private void OnUpdateChannelChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_updater is not { } updater || UpdateChannelChoice.SelectedItem is not ComboBoxItem { Tag: string tag }
            || !Enum.TryParse<UpdateChannel>(tag, out var channel) || channel == updater.Channel) { return; }
        _preferences = _preferences with { UpdateChannel = channel.ToString() };
        SavePreferences();
        updater.SetChannel(channel);
        // Switching channel is a request to look on it now, even with automatic updates off.
        _ = updater.CheckAsync(_lifetime.Token);
        ShowUpdateState();
    }

    private void OnRestartToUpdateClicked(object sender, RoutedEventArgs e)
    {
        _relaunchAfterUpdate = true;
        _ = DismissWindowAsync(keepShortcuts: false);
    }

    /// <summary>
    /// Called as the window closes: a downloaded update installs once the app
    /// has exited, and yap starts again only after "Restart to update".
    /// </summary>
    private void QueueUpdateOnExit()
    {
        if (_updater is not { Stage: UpdateStage.Ready } updater) { return; }
        if (!_relaunchAfterUpdate && !_preferences.AutoUpdate) { return; }
        var relaunch = _relaunchAfterUpdate;
        Program.AfterExit = () => updater.Install(relaunch);
    }
}
