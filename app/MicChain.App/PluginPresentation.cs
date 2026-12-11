using MicChain.EngineClient;

namespace MicChain.App;

internal static class PluginPresentation
{
    internal static bool CanRetry(PluginStatus? status, bool supportsRetry) =>
        supportsRetry && status is { Quarantined: true };

    internal static string? ChainLatency(uint samples, double? sampleRate) => ChainLatency(samples, 0, sampleRate);

    /// <summary>
    /// The chain header's delay line: what inline noise suppression and the
    /// plugins add, at the running rate. Null when they add nothing.
    /// </summary>
    internal static string? ChainLatency(uint pluginSamples, uint effectSamples, double? sampleRate)
    {
        if (sampleRate is not > 0) { return null; }
        var parts = new List<string>();
        if (effectSamples > 0) { parts.Add($"{effectSamples * 1000.0 / sampleRate.Value:0.##} ms noise suppression delay"); }
        if (pluginSamples > 0) { parts.Add($"{pluginSamples * 1000.0 / sampleRate.Value:0.##} ms plugin latency"); }
        return parts.Count == 0 ? null : string.Join(" · ", parts);
    }

    /// <summary>
    /// The delay on top of the measured latency, in ms: what the plugins report
    /// and what inline noise suppression adds. Zero while nothing runs.
    /// </summary>
    internal static (double PluginMs, double EffectMs) AddedDelayMs(AudioState? state) =>
        state?.Streams is { SampleRate: > 0 } streams
            ? (state.PluginLatencySamples * 1000.0 / streams.SampleRate, state.EffectLatencySamples * 1000.0 / streams.SampleRate)
            : (0, 0);

    /// <summary>"20 ms from noise suppression · 4 ms from plugins", or empty when they add nothing.</summary>
    internal static string AddedDelayText(double pluginMs, double effectMs, string separator = " · ")
    {
        var parts = new List<string>();
        if (effectMs > 0) { parts.Add($"{effectMs:0.#} ms from noise suppression"); }
        if (pluginMs > 0) { parts.Add($"{pluginMs:0.#} ms from plugins"); }
        return string.Join(separator, parts);
    }

    /// <summary>
    /// An effect row is marked once its delay is over this. Below it the delay is
    /// lost among the buffers; above it, lookahead limiters and linear-phase EQs
    /// (usually 10–40 ms) are what the mark is for.
    /// </summary>
    internal const double RowDelayThresholdMs = 2;

    /// <summary>
    /// The delay an effect adds to the audio, in milliseconds: its reported
    /// latency at the running rate while audio passes through it, otherwise 0.
    /// An effect that is off, or a bypassed chain, is skipped and adds nothing.
    /// </summary>
    internal static double EffectDelayMs(PluginStatus? status, double? sampleRate, bool enabled, bool chainBypassed) =>
        enabled && !chainBypassed && status is { Loaded: true, Quarantined: false, LatencySamples: > 0 } && sampleRate is > 0
            ? status.LatencySamples * 1000.0 / sampleRate.Value
            : 0;

    /// <summary>"+12 ms" for an effect row whose delay is over the threshold; otherwise null.</summary>
    internal static string? RowDelay(double delayMs) =>
        delayMs > RowDelayThresholdMs ? $"+{FormatMs(delayMs)} ms" : null;

    /// <summary>The row mark's tooltip and accessible name.</summary>
    internal static string RowDelayDescription(double delayMs) =>
        $"Adds {FormatMs(delayMs)} ms of delay to your mic";

    /// <summary>Tenths below 10 ms, where they matter; whole milliseconds above.</summary>
    private static string FormatMs(double ms) =>
        ms.ToString(ms < 9.95 ? "0.#" : "0", System.Globalization.CultureInfo.CurrentCulture);
}
