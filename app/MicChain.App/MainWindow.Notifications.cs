using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.Windows.AppNotifications;
using Microsoft.Windows.AppNotifications.Builder;

namespace MicChain.App;

/// <summary>
/// Notifications: yap's messages as cards at the bottom right (<see cref="ToastHost"/>),
/// and, when the user turns it on in Settings › Appearance, as Windows
/// notifications while yap's window is in the background, minimised or in the tray.
/// </summary>
/// <remarks>
/// Windows notifications use the Windows App SDK's AppNotificationManager.
/// yap is unpackaged, so it registers with Windows only once the setting is
/// on (registration writes yap's notification identity for the current user)
/// and gives up quietly where Windows refuses. UI test sessions never register.
/// </remarks>
public sealed partial class MainWindow
{
    private ToastHost? _toasts;
    private bool _windowActive = true;
    /// <summary>Whether Windows notifications work: null until first needed.</summary>
    private bool? _windowsNotificationsReady;
    /// <summary>Actions of the Windows notifications raised so far, by the id their button carries.</summary>
    private readonly Dictionary<string, Action> _windowsNotificationActions = [];
    private int _windowsNotificationId;
    private string? _announcedAudioProblem;
    private string? _announcedUpdate;
    private bool _settingNotificationsToggle;

    private void SetUpNotifications()
    {
        _toasts = new ToastHost();
        // Over the page, just above the footer; above the presets dialog too.
        Grid.SetRow(_toasts, 1);
        Grid.SetRowSpan(_toasts, 2);
        Canvas.SetZIndex(_toasts, 100);
        Root.Children.Add(_toasts);
        Root.SizeChanged += (_, e) => _toasts.FitTo(e.NewSize.Width);
        Activated += (_, e) => _windowActive = e.WindowActivationState != WindowActivationState.Deactivated;
        Closed += (_, _) => UnregisterWindowsNotifications();
        _settingNotificationsToggle = true;
        try { WindowsNotificationsToggle.IsOn = _preferences.WindowsNotifications; }
        finally { _settingNotificationsToggle = false; }
        ShowWindowsNotificationsStatus();
    }

    /// <summary>Shows a notification in yap and, while yap is in the background, in Windows.</summary>
    private void ShowToast(Toast toast)
    {
        if (_closed) { return; }
        if (toast.InApp) { _toasts?.Show(toast); }
        if (toast.Windows) { RaiseWindowsNotification(toast); }
    }

    /// <summary>
    /// A short message from the mixer, an effect or a command: a notification
    /// whose severity the words give (<see cref="ToastPolicy.FromMessage"/>).
    /// Warnings also reach Windows while yap is in the background. An empty
    /// text takes back the mixer's earlier warnings, which a change that went
    /// through has made stale.
    /// </summary>
    private void ShowChainMessage(string text)
    {
        if (string.IsNullOrEmpty(text))
        {
            _toasts?.DismissWhere(t => t.Source == "mixer" && t.Severity >= ToastSeverity.Warning);
            return;
        }
        var severity = ToastPolicy.FromMessage(text);
        ShowToast(new Toast(severity, text) { Source = "mixer", Windows = severity >= ToastSeverity.Warning });
    }

    /// <summary>The engine's error: yap shows it in its error bar, so only Windows hears of it, in the background.</summary>
    private void AnnounceEngineError(string message) =>
        ShowToast(new Toast(ToastSeverity.Error, "Audio engine", message) { InApp = false, Key = "engine-error" });

    /// <summary>A new audio problem (the mixer shows it in place): Windows hears of it while yap is in the background.</summary>
    private void AnnounceAudioProblem(string? message, bool error)
    {
        if (message == _announcedAudioProblem) { return; }
        _announcedAudioProblem = message;
        if (message is null) { return; }
        ShowToast(new Toast(error ? ToastSeverity.Error : ToastSeverity.Warning, "Audio", message) { InApp = false, Key = "audio-problem" });
    }

    /// <summary>A downloaded, verified update, once per version, with Restart as its action.</summary>
    private void AnnounceUpdateReady(string version)
    {
        if (_announcedUpdate == version) { return; }
        _announcedUpdate = version;
        ShowToast(new Toast(ToastSeverity.Success, $"yap {version} is ready",
            _preferences.AutoUpdate ? "Restart to update now, or it installs when yap closes." : "Restart to install it.")
        {
            Key = "update-ready", ActionLabel = "Restart",
            Action = () => OnRestartToUpdateClicked(this, new RoutedEventArgs()),
        });
    }

    // ---- Windows notifications ---------------------------------------------

    /// <summary>Whether yap's window is out of sight: not the active window, minimised, or in the tray.</summary>
    private bool InBackground => !_windowActive || _inTray || !AppWindow.IsVisible
        || AppWindow.Presenter is OverlappedPresenter { State: OverlappedPresenterState.Minimized };

    private void RaiseWindowsNotification(Toast toast)
    {
        if (!_preferences.WindowsNotifications || !InBackground || !EnsureWindowsNotifications()) { return; }
        try
        {
            var builder = new AppNotificationBuilder().AddText(toast.Title);
            if (toast.Body is { Length: > 0 } body) { builder.AddText(body); }
            if (toast.ActionLabel is { } label && toast.Action is { } action)
            {
                var id = (++_windowsNotificationId).ToString(System.Globalization.CultureInfo.InvariantCulture);
                _windowsNotificationActions[id] = action;
                builder.AddButton(new AppNotificationButton(label).AddArgument("action", id));
            }
            // One notification per key in Action Center: a newer one replaces it.
            if (toast.Key is { } key) { builder.SetTag(key).SetGroup("yap"); }
            AppNotificationManager.Default.Show(builder.BuildNotification());
        }
        catch (Exception error) when (error is not OutOfMemoryException)
        {
            // Windows refused (focus assist rules are Windows' own; this is a failure). Stay in the app.
            _windowsNotificationsReady = false;
            ShowWindowsNotificationsStatus();
        }
    }

    /// <summary>Registers yap with Windows the first time a Windows notification is needed.</summary>
    private bool EnsureWindowsNotifications()
    {
        if (_windowsNotificationsReady is { } ready) { return ready; }
        _windowsNotificationsReady = false;
        if (UiTestSession.Active) { return false; }
        try
        {
            if (!AppNotificationManager.IsSupported()) { return false; }
            var manager = AppNotificationManager.Default;
            manager.NotificationInvoked += OnWindowsNotificationInvoked;
            manager.Register();
            _windowsNotificationsReady = true;
        }
        catch (Exception error) when (error is not OutOfMemoryException) { _windowsNotificationsReady = false; }
        return _windowsNotificationsReady == true;
    }

    private void UnregisterWindowsNotifications()
    {
        if (_windowsNotificationsReady != true) { return; }
        try
        {
            AppNotificationManager.Default.NotificationInvoked -= OnWindowsNotificationInvoked;
            AppNotificationManager.Default.Unregister();
        }
        catch (Exception error) when (error is not OutOfMemoryException) { }
    }

    /// <summary>A click on one of yap's Windows notifications: yap comes forward and runs its button's action.</summary>
    private void OnWindowsNotificationInvoked(AppNotificationManager sender, AppNotificationActivatedEventArgs args)
    {
        var id = args.Arguments.TryGetValue("action", out var value) ? value : null;
        DispatcherQueue.TryEnqueue(() =>
        {
            if (_closed) { return; }
            RestoreFromTray();
            if (AppWindow.Presenter is OverlappedPresenter { State: OverlappedPresenterState.Minimized } presenter) { presenter.Restore(); }
            Activate();
            if (id is not null && _windowsNotificationActions.Remove(id, out var action)) { action(); }
        });
    }

    private void OnWindowsNotificationsToggled(object sender, RoutedEventArgs e)
    {
        if (_settingNotificationsToggle || !_preferencesReady) { return; }
        _preferences = _preferences with { WindowsNotifications = WindowsNotificationsToggle.IsOn };
        SavePreferences();
        if (_preferences.WindowsNotifications) { _ = EnsureWindowsNotifications(); }
        ShowWindowsNotificationsStatus();
    }

    /// <summary>Under the setting: why Windows notifications cannot show, when they cannot.</summary>
    private void ShowWindowsNotificationsStatus()
    {
        var unavailable = _preferences.WindowsNotifications && _windowsNotificationsReady == false && !UiTestSession.Active;
        WindowsNotificationsStatus.Text = unavailable ? "Windows did not accept yap's notifications, so they show in yap only." : string.Empty;
        WindowsNotificationsStatus.Visibility = unavailable ? Visibility.Visible : Visibility.Collapsed;
    }
}
