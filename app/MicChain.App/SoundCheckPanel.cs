using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;

namespace MicChain.App;

/// <summary>
/// The sound check: one button that records 10 seconds of the processed mic and then plays it
/// back on the monitor (or the Windows default output), a progress bar and one line of status.
/// Shown in the setup guide's microphone step and in Settings › Audio. The engine does the
/// work (soundCheck.*); this asks for it and shows where it is. <see cref="SoundCheckFlow"/>
/// holds the wording.
/// </summary>
public sealed class SoundCheckPanel : UserControl
{
    private static readonly TimeSpan PollInterval = TimeSpan.FromMilliseconds(150);

    private readonly Button _button = new() { Content = SoundCheckFlow.ButtonLabel(null), MinWidth = 120 };
    private readonly TextBlock _status = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly ProgressBar _progress = new() { Minimum = 0, Maximum = 1, Visibility = Visibility.Collapsed };
    private readonly DispatcherTimer _poll = new() { Interval = PollInterval };
    private SoundCheckState? _state;
    private bool _running, _busy, _polling, _asking;
    private EngineConnection? _renderedEngine;
    private Task _starting = Task.CompletedTask, _stopping = Task.CompletedTask;
    /// <summary>The phase a screen reader last heard about; the countdown alone is not announced.</summary>
    private string? _announced;

    /// <summary>The connected engine, or null; asked each time, so a reconnect is picked up.</summary>
    public Func<EngineConnection?>? Engine { get; set; }

    public Func<Task>? StartRequested { get; set; }

    public SoundCheckPanel()
    {
        AutomationProperties.SetAutomationId(_button, "SoundCheckButton");
        AutomationProperties.SetAutomationId(_status, "SoundCheckStatus");
        AutomationProperties.SetLiveSetting(_status, AutomationLiveSetting.Polite);
        AutomationProperties.SetName(_progress, "Sound check progress");
        ToolTipService.SetToolTip(_button, "Record 10 seconds of your mic with its effects, then hear it back");
        _button.Click += async (_, _) =>
        {
            if (!_running && StartRequested is not null) { await StartRequested(); }
            else { await ToggleAsync(); }
        };
        _poll.Tick += async (_, _) => await PollAsync();

        var title = TextStyles.Text("Sound check", TextStyles.Body);
        var text = new StackPanel { Spacing = 2, VerticalAlignment = VerticalAlignment.Center };
        text.Children.Add(title);
        text.Children.Add(_status);
        var row = new Grid { ColumnSpacing = 12 };
        row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        _button.VerticalAlignment = VerticalAlignment.Center;
        row.Children.Add(text);
        row.Children.Add(_button); Grid.SetColumn(_button, 1);
        var panel = new StackPanel { Spacing = 8 };
        panel.Children.Add(row);
        panel.Children.Add(_progress);
        Content = panel;
        // A check left recording on a page nobody looks at would play back out of nowhere.
        Unloaded += async (_, _) => await CancelAsync();
        Render();
    }

    /// <summary>Whether audio runs; the check needs it. Called whenever the window's state changes.</summary>
    public void SetAudio(bool running)
    {
        if (_running == running && ReferenceEquals(_renderedEngine, Engine?.Invoke())) { return; }
        _running = running;
        // Stopping audio ends a check under way; ask once for how it ended.
        if (!running && SoundCheckFlow.IsActive(_state)) { _ = PollAsync(); }
        Render();
    }

    /// <summary>Starts a check, as the button does when none runs.</summary>
    public Task StartAsync() => _starting.IsCompleted && _stopping.IsCompleted ? _starting = StartCoreAsync() : _starting;

    private async Task StartCoreAsync()
    {
        if (_busy || !_running || Engine?.Invoke() is not { } engine || !SoundCheckFlow.Supported(engine.Info.Capabilities)) { return; }
        _busy = true;
        Render();
        try
        {
            _state = await engine.StartSoundCheckAsync(SoundCheckFlow.Seconds);
            StartPolling();
        }
        catch (Exception error) when (error is EngineException or IOException or OperationCanceledException or ObjectDisposedException)
        {
            _state = new SoundCheckState("stopped", 0, 0, null, null, $"The sound check could not start. {error.Message}");
        }
        finally { _busy = false; Render(); }
    }

    private async Task ToggleAsync()
    {
        if (SoundCheckFlow.IsActive(_state)) { await CancelAsync(); }
        else { await StartAsync(); }
    }

    public Task CancelAsync() => _stopping.IsCompleted ? _stopping = CancelCoreAsync() : _stopping;

    private async Task CancelCoreAsync()
    {
        await _starting;
        if (SoundCheckFlow.IsActive(_state)) { await StopAsync(); }
        StopPolling();
    }

    private async Task StopAsync()
    {
        if (Engine?.Invoke() is not { } engine) { return; }
        try { _state = await engine.StopSoundCheckAsync(); }
        catch (Exception error) when (error is EngineException or IOException or OperationCanceledException or ObjectDisposedException)
        {
            _state = null;
        }
        StopPolling();
        Render();
    }

    private void StartPolling()
    {
        _polling = true;
        _poll.Start();
    }

    private void StopPolling()
    {
        _polling = false;
        _poll.Stop();
    }

    private async Task PollAsync()
    {
        // One question at a time: a slow reply must not let the timer pile up more.
        if (_asking) { return; }
        if (Engine?.Invoke() is not { } engine) { StopPolling(); _state = null; Render(); return; }
        _asking = true;
        var polling = _polling;
        try
        {
            var state = await engine.GetSoundCheckAsync();
            // Stopped meanwhile: the stop's own answer is newer than this one.
            if (polling && !_polling) { return; }
            _state = state;
        }
        catch (Exception error) when (error is EngineException or IOException or OperationCanceledException or ObjectDisposedException)
        {
            StopPolling();
            _state = null;
        }
        finally { _asking = false; }
        if (!SoundCheckFlow.IsActive(_state)) { StopPolling(); }
        Render();
    }

    private void Render()
    {
        _renderedEngine = Engine?.Invoke();
        var supported = _renderedEngine is { } engine && SoundCheckFlow.Supported(engine.Info.Capabilities);
        var active = SoundCheckFlow.IsActive(_state);
        var label = SoundCheckFlow.ButtonLabel(_state);
        var needsSetup = !active && !_running && StartRequested is not null;
        _button.Content = needsSetup ? "Open mic setup" : label;
        AutomationProperties.SetName(_button, needsSetup ? "Open mic setup" : active ? "Stop the sound check" : "Run a sound check");
        _button.IsEnabled = !_busy && supported && (active || _running || needsSetup);
        var text = !supported && Engine?.Invoke() is not null
            ? "This audio engine is older than the app; restart yap to use the sound check."
            : SoundCheckFlow.Describe(_state, _running);
        if (_status.Text != text) { _status.Text = text; }
        var phase = _state?.Phase;
        if (phase != _announced)
        {
            _announced = phase;
            if (FrameworkElementAutomationPeer.FromElement(_status) is { } peer) { peer.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged); }
        }
        _progress.Visibility = active || _polling ? Visibility.Visible : Visibility.Collapsed;
        _progress.IsIndeterminate = _state?.Phase == "waiting";
        _progress.Value = SoundCheckFlow.Progress(_state);
    }
}
