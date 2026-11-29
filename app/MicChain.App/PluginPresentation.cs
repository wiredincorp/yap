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
}
