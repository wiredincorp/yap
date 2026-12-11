using MicChain.EngineClient;

namespace MicChain.App;

internal static class PluginPresentation
{
    internal static bool CanRetry(PluginStatus? status, bool supportsRetry) =>
        supportsRetry && status is { Quarantined: true };

    internal static string? ChainLatency(uint samples, double? sampleRate) =>
        samples > 0 && sampleRate is > 0
            ? $"{samples * 1000.0 / sampleRate.Value:0.##} ms plugin latency"
            : null;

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
