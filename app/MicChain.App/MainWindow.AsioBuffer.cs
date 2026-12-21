using MicChain.EngineClient;
using Microsoft.UI.Xaml;

namespace MicChain.App;

/// <summary>
/// The ASIO buffer under Settings › Audio engine: the driver's sizes as Lowest, Balanced and
/// Safe, and a one-step-up suggestion when the input keeps dropping out. The engine applies a
/// new size by stopping the input and opening it again; a running driver is never changed.
/// </summary>
public sealed partial class MainWindow
{
    private readonly AsioDropoutWatch _asioDropouts = new();
    private readonly System.Diagnostics.Stopwatch _asioClock = System.Diagnostics.Stopwatch.StartNew();
    /// <summary>The stream the title bar last suggested a step up for, so it says so once.</summary>
    private string? _asioSuggested;
    /// <summary>The sizes last seen, kept while the input is stopped or reopening for a new size.</summary>
    private AsioBufferState? _asioSizes;
    private int _asioRate;

    /// <summary>Engines with "asio.buffer.v1" take a buffer choice and report the driver's sizes.</summary>
    private static bool SupportsAsioBuffer(EngineConnection? engine) =>
        engine?.Info.Capabilities?.Contains("asio.buffer.v1") == true;

    private AsioBuffer? SelectedAsioBuffer() =>
        AsioBufferChoice.SelectedItem is AsioBufferOption option ? option.Value : null;

    /// <summary>
    /// Shows the picker once the input has opened an ASIO driver (or while a choice other than
    /// Balanced is saved, so it can be put back). <paramref name="select"/> takes the saved choice;
    /// otherwise the one on screen stays while a change is on its way to the engine.
    /// </summary>
    private void ShowAsioBuffer(AudioState? state, bool select)
    {
        var supported = SupportsAsioBuffer(_engine);
        // While the path is stopped or reopening there are no streams: keep what the driver
        // offered, so the picker does not blink out while a new size is applied.
        var sizes = state?.Streams is { } streams ? streams.Capture.AsioBuffer : _asioSizes;
        _asioSizes = sizes;
        var saved = state?.Settings.AsioBuffer ?? AsioBuffer.Balanced;
        AsioBufferRow.Visibility = supported && (sizes is not null || saved != AsioBuffer.Balanced)
            ? Visibility.Visible : Visibility.Collapsed;
        if (!supported) { return; }
        if (AsioBufferSetting.Description.Length == 0) { AsioBufferSetting.Description = AsioBufferAdvice.Trade; }
        var options = AsioBufferAdvice.Options(sizes, state?.Streams?.SampleRate ?? _asioRate);
        if (state?.Streams is { SampleRate: > 0 } running) { _asioRate = running.SampleRate; }
        var current = select ? saved : SelectedAsioBuffer() ?? saved;
        var showing = _showingState;
        _showingState = true;
        try
        {
            if (AsioBufferChoice.ItemsSource is not IReadOnlyList<AsioBufferOption> shown || !shown.SequenceEqual(options))
            {
                AsioBufferChoice.ItemsSource = options;
            }
            var index = options.ToList().FindIndex(option => option.Value == current);
            if (AsioBufferChoice.SelectedIndex != index) { AsioBufferChoice.SelectedIndex = index; }
        }
        finally { _showingState = showing; }
        ShowAsioBufferHint();
    }

    /// <summary>The suggestion under the picker, while the input on ASIO keeps dropping out.</summary>
    private void ShowAsioBufferHint()
    {
        var streams = _state?.Streams;
        var key = AsioBufferAdvice.StreamKey(streams?.Capture);
        var sizes = streams?.Capture.AsioBuffer;
        var text = _asioDropouts.GlitchingFor(key) && sizes is not null && SupportsAsioBuffer(_engine)
            ? AsioBufferAdvice.Suggestion(sizes, streams!.SampleRate)
            : null;
        AsioBufferHint.Visibility = text is null ? Visibility.Collapsed : Visibility.Visible;
        if (text is null || sizes?.StepUp is not { } up) { return; }
        AsioBufferHintText.Text = text;
        AsioBufferStepUp.Content = $"Use {AsioBufferAdvice.Name(up)}";
        AsioBufferStepUp.Tag = up;
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(AsioBufferStepUp,
            $"Use the {AsioBufferAdvice.Name(up)} ASIO buffer; audio stops for a moment");
    }

    /// <summary>Feeds the dropout counters of a meter update to the watch.</summary>
    private void WatchAsioDropouts(AudioMeters meters)
    {
        var capture = _state?.Streams?.Capture;
        var key = SupportsAsioBuffer(_engine) ? AsioBufferAdvice.StreamKey(capture) : null;
        var was = _asioDropouts.GlitchingFor(key);
        var glitching = _asioDropouts.Observe(key, _asioClock.Elapsed, meters.CaptureGlitches + meters.Underruns);
        if (glitching == was) { return; }
        ShowAsioBufferHint();
        if (glitching && key != _asioSuggested && capture?.AsioBuffer?.StepUp is { } up)
        {
            _asioSuggested = key;
            ShowToast(new Toast(ToastSeverity.Warning, "The ASIO input is dropping out.", $"Settings › Audio suggests the {AsioBufferAdvice.Name(up)} buffer.")
            {
                Key = "asio-buffer", ActionLabel = "Show me", Action = () => FocusAudio(AsioBufferRow),
            });
        }
    }

    /// <summary>Takes the suggested step: the picker's change is applied like any other setting.</summary>
    private void OnAsioBufferStepUpClicked(object sender, RoutedEventArgs e)
    {
        if (AsioBufferStepUp.Tag is not AsioBuffer up || AsioBufferChoice.ItemsSource is not IReadOnlyList<AsioBufferOption> options) { return; }
        var index = options.ToList().FindIndex(option => option.Value == up);
        if (index >= 0) { AsioBufferChoice.SelectedIndex = index; }
        AsioBufferHint.Visibility = Visibility.Collapsed;
    }
}
