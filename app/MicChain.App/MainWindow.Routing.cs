using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Media;

namespace MicChain.App;

/// <summary>
/// The Routing view of narrow windows, laid out like a DAW's audio settings:
/// devices and levels, monitoring, the audio engine, and what the stream is
/// actually doing. Its controls mirror the ones under Settings › Audio, which
/// stay the single source of the configuration sent to the engine: a change
/// here sets the matching Settings control and applies it.
/// </summary>
public sealed partial class MainWindow
{
    /// <summary>Set while the Routing controls are being filled from the state, so they don't apply it back.</summary>
    private bool _syncingRouting;
    /// <summary>Set while a Routing control writes to its Settings twin, so Settings doesn't apply it as well.</summary>
    private bool _mirroringRouting;

    /// <summary>Sets a Settings control from its Routing twin without that change applying itself.</summary>
    private void Mirror(Action set)
    {
        _mirroringRouting = true;
        try { set(); }
        finally { _mirroringRouting = false; }
    }
    /// <summary>Applies slider changes once a drag pauses, instead of on every step.</summary>
    private DispatcherTimer? _routingApply;
    private (ulong Underruns, ulong Gaps, ulong Dropped, double LatencyMs)? _lastRoutingMeters;

    private void SetRoutingEnabled(bool enabled)
    {
        RoutingLevels.IsEnabled = enabled;
        RoutingMonitoring.IsEnabled = enabled;
        RoutingEngine.IsEnabled = enabled;
    }

    /// <summary>Fills the Routing controls from the Settings controls and the engine's state.</summary>
    private void SyncRouting()
    {
        _syncingRouting = true;
        try
        {
            var settings = _state?.Settings;
            var streams = _state?.Streams;

            // Input channel: all, or one of the device's channels.
            var configured = settings?.CaptureChannel;
            var channels = Math.Max(streams?.Capture.Channels ?? 2, (configured ?? 0) + 1);
            if (RoutingChannel.Items.Count != channels + 1)
            {
                var items = new List<string> { "All channels" };
                for (var i = 1; i <= channels; i++) { items.Add($"Channel {i}"); }
                RoutingChannel.ItemsSource = items;
            }
            var channelIndex = configured is { } c ? c + 1 : 0;
            if (RoutingChannel.SelectedIndex != channelIndex) { RoutingChannel.SelectedIndex = channelIndex; }

            // Sliders being dragged keep the user's value until it is applied.
            var applying = _routingApply?.IsEnabled == true;
            if (!applying && settings is not null)
            {
                if (RoutingGain.Value != settings.GainDb) { RoutingGain.Value = settings.GainDb; }
                if (RoutingMargin.Value != settings.MarginMs) { RoutingMargin.Value = settings.MarginMs; }
            }
            ShowRoutingGain();
            ShowRoutingMargin();

            if (RoutingMonitor.IsOn != (MonitorButton.IsChecked == true)) { RoutingMonitor.IsOn = MonitorButton.IsChecked == true; }
            if (!ReferenceEquals(RoutingMonitorDevice.ItemsSource, MonitorDevice.ItemsSource)) { RoutingMonitorDevice.ItemsSource = MonitorDevice.ItemsSource; }
            if (RoutingMonitorDevice.SelectedIndex != MonitorDevice.SelectedIndex) { RoutingMonitorDevice.SelectedIndex = MonitorDevice.SelectedIndex; }

            var presets = SupportsEngineOptions(_engine);
            var custom = !presets || SelectedEnginePreset() == EnginePreset.Custom;
            RoutingPresetChoice.Visibility = presets ? Visibility.Visible : Visibility.Collapsed;
            if (presets)
            {
                RoutingEngineAuto.IsChecked = !custom;
                RoutingEngineCustom.IsChecked = custom;
            }
            RoutingEngineSummary.Text = custom
                ? "Your own options. Exclusive mode, the ASIO driver and cable delay are under All settings."
                : EngineSummaryText(streams);
            RoutingEngineCustomOptions.Visibility = custom ? Visibility.Visible : Visibility.Collapsed;
            if (RoutingLowLatency.IsOn != (LowLatency.IsOn)) { RoutingLowLatency.IsOn = LowLatency.IsOn; }
            if (RoutingAsio.IsOn != (Asio.IsOn)) { RoutingAsio.IsOn = Asio.IsOn; }
            RoutingMargin.IsEnabled = presets;

            var asioDriver = _state is { } state && SupportsAsioChoice(_engine) ? AudioNotices.AsioPanelDriver(state.Streams, state.Settings) : null;
            RoutingAsioPanel.Visibility = asioDriver is null ? Visibility.Collapsed : Visibility.Visible;
            var asioName = asioDriver is null ? "Open ASIO control panel" : $"Open {asioDriver} control panel";
            Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(RoutingAsioPanel, asioName);
            ToolTipService.SetToolTip(RoutingAsioPanel, asioName);
        }
        finally { _syncingRouting = false; }
        ShowRoutingStream();
    }

    /// <summary>The Stream card: state, rate, each device's format and mode.</summary>
    private void ShowRoutingStream()
    {
        var status = _engine is null ? "Disconnected" : _state?.Status switch
        {
            AudioStatus.Running => "Running",
            AudioStatus.Recovering => "Reconnecting",
            _ => "Stopped",
        };
        RoutingStatusText.Text = status;
        RoutingStatusDot.Fill = _state?.Status switch
        {
            AudioStatus.Running when _engine is not null => new SolidColorBrush(Windows.UI.Color.FromArgb(255, 108, 203, 95)),
            AudioStatus.Recovering when _engine is not null => new SolidColorBrush(Windows.UI.Color.FromArgb(255, 255, 196, 0)),
            _ => (Brush)Application.Current.Resources["TextFillColorTertiaryBrush"],
        };
        if (_state?.Streams is { } streams)
        {
            RoutingRate.Text = $"{streams.SampleRate / 1000.0:0.###} kHz" + (streams.Capture.NativeFormat && streams.Render.NativeFormat ? "" : " · converted");
            RoutingInputName.Text = streams.Capture.DeviceName;
            RoutingInputInfo.Text = StreamFormat(streams.Capture, streams.SampleRate);
            RoutingOutputName.Text = streams.Render.DeviceName;
            RoutingOutputInfo.Text = StreamFormat(streams.Render, streams.SampleRate);
            ToolTipService.SetToolTip(RoutingInputInfo, AudioNotices.StreamNotes(streams) is { Length: > 0 } notes ? notes : null);
        }
        else
        {
            RoutingRate.Text = "—";
            RoutingInputName.Text = RoutingOutputName.Text = "—";
            RoutingInputInfo.Text = RoutingOutputInfo.Text = string.Empty;
            RoutingLatency.Text = RoutingHealth.Text = "—";
            _lastRoutingMeters = null;
            ToolTipService.SetToolTip(RoutingInputInfo, null);
        }
    }

    /// <summary>"2 ch · 10 ms period · Shared", with the ASIO driver or exclusive mode when used.</summary>
    internal static string StreamFormat(StreamInfo stream, int sampleRate)
    {
        var period = sampleRate > 0 ? stream.PeriodFrames * 1000.0 / sampleRate : 0;
        var mode = stream.AsioDriver is { Length: > 0 } driver ? $"ASIO · {driver}"
            : stream.Exclusive ? "Exclusive"
            : "Shared";
        var cable = stream.CableRecording is not null ? " · virtual cable" : string.Empty;
        return $"{stream.Channels} ch · {period:0.##} ms period · {mode}{cable}";
    }

    /// <summary>Latency and glitch counters, from the meter updates (about 20 a second; text changes only when they do).</summary>
    private void ShowRoutingMeters(AudioMeters meters, double totalMs, double pluginMs)
    {
        if (RoutingPage.Visibility != Visibility.Visible) { return; }
        var shown = (meters.Underruns, meters.CaptureGlitches, meters.DroppedFrames, Math.Round(totalMs));
        if (_lastRoutingMeters == shown) { return; }
        _lastRoutingMeters = shown;
        RoutingLatency.Text = pluginMs > 0 ? $"≈{totalMs:0} ms, including {pluginMs:0.#} ms from plugins" : $"≈{totalMs:0} ms";
        RoutingHealth.Text = meters.Underruns + meters.CaptureGlitches + meters.DroppedFrames == 0
            ? "No dropouts"
            : $"{meters.Underruns} underruns · {meters.CaptureGlitches} gaps · {meters.DroppedFrames} dropped";
    }

    private void ShowRoutingGain()
    {
        var db = RoutingGain.Value;
        RoutingGainText.Text = Math.Abs(db) < 0.05 ? "0.0 dB" : $"{db:+0.0;−0.0} dB";
    }

    private void ShowRoutingMargin() => RoutingMarginText.Text = $"{RoutingMargin.Value:0.#} ms";

    private void OnRoutingChannelChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_syncingRouting || RoutingChannel.SelectedIndex < 0) { return; }
        Mirror(() => CaptureChannel.Value = RoutingChannel.SelectedIndex);
        ApplyRoutingNow();
    }

    private void OnRoutingGainChanged(object sender, RangeBaseValueChangedEventArgs e)
    {
        ShowRoutingGain();
        if (_syncingRouting) { return; }
        Mirror(() => GainDb.Value = Math.Round(e.NewValue * 2) / 2);
        QueueRoutingApply(TimeSpan.FromMilliseconds(120));
    }

    private void OnRoutingGainReset(object sender, Microsoft.UI.Xaml.Input.DoubleTappedRoutedEventArgs e)
    {
        RoutingGain.Value = 0;
        e.Handled = true;
    }

    private void OnRoutingMarginChanged(object sender, RangeBaseValueChangedEventArgs e)
    {
        ShowRoutingMargin();
        if (_syncingRouting) { return; }
        Mirror(() => MarginMs.Value = e.NewValue);
        // The margin restarts the streams, so wait for the drag to settle.
        QueueRoutingApply(TimeSpan.FromMilliseconds(500));
    }

    private void OnRoutingMonitorToggled(object sender, RoutedEventArgs e)
    {
        if (_syncingRouting || (MonitorButton.IsChecked == true) == RoutingMonitor.IsOn) { return; }
        MonitorButton.IsChecked = RoutingMonitor.IsOn;
        OnMonitorClicked(this, new RoutedEventArgs());
    }

    private async void OnRoutingMonitorDeviceChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_syncingRouting || RoutingMonitorDevice.SelectedValue is var id && Equals(id, MonitorDevice.SelectedValue)) { return; }
        await SelectComboChoiceAsync(MonitorDevice, RoutingMonitorDevice.SelectedValue as string);
        SyncRouting();
    }

    private async void OnRoutingEnginePresetChecked(object sender, RoutedEventArgs e)
    {
        if (_syncingRouting) { return; }
        var preset = RoutingEngineCustom.IsChecked == true ? EnginePreset.Custom : EnginePreset.Auto;
        if (preset == SelectedEnginePreset()) { return; }
        await SetEnginePresetAsync(preset);
        SyncRouting();
    }

    private void OnRoutingEngineOptionToggled(object sender, RoutedEventArgs e)
    {
        if (_syncingRouting) { return; }
        Mirror(() => { LowLatency.IsOn = RoutingLowLatency.IsOn; Asio.IsOn = RoutingAsio.IsOn; });
        ApplyRoutingNow();
    }

    private void OnRoutingMoreClicked(object sender, RoutedEventArgs e) => ShowSettingsTab(AudioTab);

    private void QueueRoutingApply(TimeSpan delay)
    {
        if (_routingApply is null)
        {
            _routingApply = new DispatcherTimer();
            _routingApply.Tick += (_, _) =>
            {
                // A command already running: try again on the next tick.
                if (_busy) { return; }
                _routingApply.Stop();
                ApplyRoutingNow();
            };
        }
        _routingApply.Stop();
        _routingApply.Interval = delay;
        _routingApply.Start();
    }

    /// <summary>Sends the Settings controls' configuration, as Settings › Audio › Apply does.</summary>
    private async void ApplyRoutingNow()
    {
        if (_engine is null) { return; }
        if (_busy) { QueueRoutingApply(TimeSpan.FromMilliseconds(120)); return; }
        await RunCommandAsync(async engine => ShowState(await engine.ConfigureAudioAsync(Configuration(), _lifetime.Token), true));
    }
}
