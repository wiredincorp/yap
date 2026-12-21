using Microsoft.UI.Dispatching;

namespace MicChain.App;

/// <summary>
/// Global hotkeys (Settings › Hotkeys): mute, push-to-talk, the monitor,
/// stopping sounds and a key per soundboard pad. They are registered with
/// Windows while yap runs, including when its window is hidden in the tray.
/// </summary>
public sealed partial class MainWindow
{
    private GlobalHotkeys? _hotkeys;
    private HotkeysView? _hotkeysView;
    private readonly HotkeyIntent _hotkeyIntent = new();
    private DispatcherQueueTimer? _pushToTalkTail;
    private int _hotkeyGeneration;
    private bool _hotkeyIntentQueued;

    private volatile bool _inTray;
    private bool _closingWindow, _exiting;

    internal void RestoreFromTray()
    {
        if (!_inTray || _closed) { return; }
        _inTray = false;
        AppWindow.Show();
        UpdateMixerView();
    }

    private void OnWindowClosing(Microsoft.UI.Windowing.AppWindow sender, Microsoft.UI.Windowing.AppWindowClosingEventArgs args)
    {
        if (_exiting || _closed) { return; }
        var keepShortcuts = _preferences.Hotkeys is { Count: > 0 } && _engine is not null;
        if (!keepShortcuts && !_guide.IsOpen && _guideCleanup.IsCompleted && !_closingWindow) { return; }
        args.Cancel = true;
        // Finish the native close event before hiding or closing the window.
        DispatcherQueue.TryEnqueue(async () => await DismissWindowAsync(keepShortcuts));
    }

    private async Task DismissWindowAsync(bool keepShortcuts)
    {
        if (_closed || _closingWindow) { return; }
        _closingWindow = true;
        try
        {
            _hotkeysView?.StopCapture();
            _pushToTalkTail?.Stop();
            var wasTalking = _hotkeyIntent.Talking || _hotkeyIntent.Mute == true;
            _hotkeyIntent.StopTalking();
            if (_guide.IsOpen) { _guide.Close(); }
            await _guideCleanup;
            await _micPreview.CancelAsync();
            await SettingsSoundCheck.CancelAsync();
            if (wasTalking && _engine is not null)
            {
                if (await WaitIdleAsync() && _state?.Settings.Muted == false)
                {
                    MuteButton.IsChecked = true;
                    await ApplyMuteAsync();
                }
                if (_engine is not null && _state?.Settings.Muted != true)
                {
                    ShowChainMessage("Couldn’t mute your mic. Check the connection and try closing again.");
                    _relaunchAfterUpdate = false;
                    return;
                }
            }
            if (keepShortcuts && _engine is not null)
            {
                _inTray = true;
                _input.Reset();
                _output.Reset();
                UpdateMixerView();
                AppWindow.Hide();
            }
            else
            {
                _exiting = true;
                Close();
            }
        }
        finally { _closingWindow = false; }
    }

    private void SetUpHotkeys()
    {
        _hotkeysView = new HotkeysView(() => _preferences.Hotkeys, SaveHotkeys, () => _soundboardView?.Clips ?? []);
        _hotkeysView.CaptureChanged += (_, capturing) => _ = RegisterHotkeysAsync(suspend: capturing);
        HotkeysHost.Content = _hotkeysView;
        if (_soundboardView is { } soundboard)
        {
            soundboard.ClipsChanged += (_, _) =>
            {
                if (_hotkeysView is { Capturing: false } view) { view.Render(); }
                _ = RegisterHotkeysAsync();
            };
            soundboard.HotkeyRequested += (_, id) =>
            {
                ShowSettingsTab(HotkeysTab);
                DispatcherQueue.TryEnqueue(DispatcherQueuePriority.Low, () => _hotkeysView?.Capture(HotkeyAction.Pad(id)));
            };
        }
        _pushToTalkTail = DispatcherQueue.CreateTimer();
        _pushToTalkTail.Interval = HotkeyIntent.PushToTalkTail;
        _pushToTalkTail.IsRepeating = false;
        _pushToTalkTail.Tick += (_, _) => { _hotkeyIntent.StopTalking(); FlushHotkeyIntent(); };
        // Nothing to register until the user sets a key: no thread, no hotkeys.
        if (_preferences.Hotkeys is not null) { _ = RegisterHotkeysAsync(); }
    }

    private void SaveHotkeys(Dictionary<string, string>? bindings)
    {
        _preferences = _preferences with { Hotkeys = bindings };
        SavePreferences();
        _soundboardView?.RefreshHotkeys();
        _ = RegisterHotkeysAsync();
    }

    /// <summary>
    /// Registers the saved hotkeys again and shows how each one stands. While a
    /// Settings row takes a key (<paramref name="suspend"/>), none are registered.
    /// </summary>
    private async Task RegisterHotkeysAsync(bool suspend = false)
    {
        if (_closed) { return; }
        if (_hotkeyIntent.Talking)
        {
            _pushToTalkTail?.Stop();
            _hotkeyIntent.StopTalking();
            FlushHotkeyIntent();
        }
        var generation = ++_hotkeyGeneration;
        var plan = HotkeyPlan.Build(_preferences.Hotkeys, _soundboardView?.Clips.Select(c => c.Id) ?? [],
            action => HotkeyAction.Title(action, id => _soundboardView?.Clips.FirstOrDefault(c => c.Id == id)?.Name));
        _hotkeysView?.ShowStatus(plan);
        List<GlobalHotkeys.Registration> keys = suspend ? [] : HotkeyPlan.ToRegister(plan)
            .Select(e => new GlobalHotkeys.Registration(e.Action, e.Key!.Value, e.Action == HotkeyAction.PushToTalk)).ToList();
        if (keys.Count == 0 && _hotkeys is null) { return; }
        if (_hotkeys is null)
        {
            _hotkeys = new GlobalHotkeys();
            _hotkeys.Pressed += action => DispatcherQueue.TryEnqueue(() => OnHotkeyPressed(action));
            _hotkeys.Released += action => DispatcherQueue.TryEnqueue(() => OnHotkeyReleased(action));
        }
        var results = await _hotkeys.ApplyAsync(keys);
        // A later change (or the window closing) already replaced this one.
        if (_closed || generation != _hotkeyGeneration) { return; }
        _hotkeysView?.ShowStatus(HotkeyPlan.WithResults(plan, results));
    }

    private void OnHotkeyPressed(string action)
    {
        if (_closed || _closingWindow || _exiting) { return; }
        if (_guideStartedAudio && !OutputIsCable && action is HotkeyAction.Mute or HotkeyAction.PushToTalk) { return; }
        switch (action)
        {
            case HotkeyAction.Mute:
                _hotkeyIntent.ToggleMute(MuteButton.IsChecked == true);
                FlushHotkeyIntent();
                break;
            case HotkeyAction.PushToTalk:
                _pushToTalkTail?.Stop();
                _hotkeyIntent.Talk();
                FlushHotkeyIntent();
                break;
            case HotkeyAction.Monitor:
                _hotkeyIntent.ToggleMonitor(MonitorButton.IsChecked == true);
                FlushHotkeyIntent();
                break;
            case HotkeyAction.StopSounds:
                if (_soundboardView is { } board) { _ = board.StopAllAsync(); }
                break;
            default:
                if (HotkeyAction.PadId(action) is { } id && _soundboardView is { } soundboard) { _ = soundboard.PlayByIdAsync(id); }
                break;
        }
    }

    private void OnHotkeyReleased(string action)
    {
        if (_closed || action != HotkeyAction.PushToTalk) { return; }
        _pushToTalkTail?.Stop();
        _pushToTalkTail?.Start();
    }

    /// <summary>After an engine request: a hotkey that came during it is sent now.</summary>
    private void QueueHotkeyIntent()
    {
        if (_closed || _hotkeyIntentQueued || (_hotkeyIntent.Mute is null && _hotkeyIntent.Monitor is null)) { return; }
        _hotkeyIntentQueued = true;
        DispatcherQueue.TryEnqueue(() => { _hotkeyIntentQueued = false; FlushHotkeyIntent(); });
    }

    /// <summary>
    /// Sends what the hotkeys want, one request at a time, through the same
    /// path as the footer's buttons. While another request runs it waits for
    /// <see cref="QueueHotkeyIntent"/>.
    /// </summary>
    private void FlushHotkeyIntent()
    {
        if (_closed || _busy || _showingState || _engine is null || _state is not { } state) { return; }
        if (_hotkeyIntent.TakeMute(state.Settings.Muted) is { } mute)
        {
            MuteButton.IsChecked = mute;
            _ = ApplyMuteAsync();
            return;
        }
        if (_hotkeyIntent.TakeMonitor(state.Settings.MonitorEnabled) is { } monitor)
        {
            MonitorButton.IsChecked = monitor;
            _ = ApplyMonitorAsync();
        }
    }
}
