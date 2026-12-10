using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// A plugin setting that can lower the plugin's delay, found by its name.
/// <paramref name="Advice"/> says what to set it to and <paramref name="Trade"/>
/// what that costs, both as sentences.
/// </summary>
internal sealed record LatencyHint(PluginParameter Parameter, string Advice, string Trade);

internal static class PluginPresentation
{
    /// <summary>
    /// An effect row shows its delay above this many milliseconds. Below it the
    /// delay is lost in the device buffers (the roadmap's "about 2 ms").
    /// </summary>
    internal const double RowDelayThresholdMs = 2;

    internal static bool CanRetry(PluginStatus? status, bool supportsRetry) =>
        supportsRetry && status is { Quarantined: true };

    internal static string? ChainLatency(uint samples, double? sampleRate) =>
        samples > 0 && sampleRate is > 0
            ? $"{samples * 1000.0 / sampleRate.Value:0.##} ms plugin latency"
            : null;

    /// <summary>A plugin's delay in milliseconds at the running rate; null when it reports none or the rate is unknown.</summary>
    internal static double? DelayMs(uint samples, double? sampleRate) =>
        samples > 0 && sampleRate is > 0 ? samples * 1000.0 / sampleRate.Value : null;

    /// <summary>"+12 ms" for a row whose effect adds more than <see cref="RowDelayThresholdMs"/>; otherwise null.</summary>
    internal static string? RowDelay(uint samples, double? sampleRate) =>
        DelayMs(samples, sampleRate) is { } ms && ms > RowDelayThresholdMs ? $"+{FormatMs(ms)} ms" : null;

    /// <summary>The row's tooltip: what the figure means, and that an effect turned off adds nothing.</summary>
    internal static string RowDelayTip(uint samples, double sampleRate, bool enabled)
    {
        var ms = FormatMs(samples * 1000.0 / sampleRate);
        return enabled
            ? $"Adds {ms} ms of delay ({samples} samples, reported by the plugin)"
            : $"Adds {ms} ms of delay when it is on ({samples} samples, reported by the plugin)";
    }

    /// <summary>One decimal under 10 ms, whole milliseconds from there.</summary>
    internal static string FormatMs(double ms) => ms < 9.95 ? $"{ms:0.#}" : $"{ms:0}";

    /// <summary>
    /// The plugin's own low-latency, zero-lookahead or minimum-phase setting,
    /// when one of its parameters is named like one and is not already set
    /// that way. Null when none is found: VST3 has no standard flag for it, so
    /// names are all yap can go by.
    /// </summary>
    internal static LatencyHint? LowLatencyHint(IEnumerable<PluginParameter> parameters)
    {
        LatencyHint? best = null;
        var bestRank = int.MaxValue;
        foreach (var parameter in parameters)
        {
            if (parameter.ReadOnly || parameter.Hidden || parameter.Bypass) { continue; }
            if (Classify(parameter) is not { } found || found.Rank >= bestRank) { continue; }
            best = found.Hint;
            bestRank = found.Rank;
        }
        return best;
    }

    private static (int Rank, LatencyHint Hint)? Classify(PluginParameter parameter)
    {
        var name = Normalize(parameter.Title);
        var toggle = parameter.StepCount == 1;
        var on = parameter.Value >= 0.5;
        var atZero = parameter.Value <= 1e-4;
        const string QualityTrade = "Some plugins spend more CPU or a little quality in that mode.";

        // A switch or mode that says what it does: the plugin's own answer.
        if (Has(name, "low latency", "lowlatency", "zero latency", "zerolatency", "no latency", "live mode"))
        {
            if (toggle && on) { return null; }
            return (0, new(parameter, toggle ? "Turn it on." : "Choose its low-latency setting.", QualityTrade));
        }
        if (Has(name, "lookahead", "look ahead"))
        {
            if (atZero) { return null; }
            return (1, new(parameter, toggle ? "Turn it off." : "Set it to 0, or as low as it goes.",
                "With less lookahead, the fastest peaks can get through before it reacts."));
        }
        if (Has(name, "linear phase", "linphase", "lin phase"))
        {
            if (toggle && !on) { return null; }
            return (2, new(parameter, toggle ? "Turn it off." : "Choose minimum or zero-latency phase.",
                "Minimum phase shifts the phase a little around steep EQ moves; most voices won't show it."));
        }
        if (Has(name, "phase mode", "minimum phase", "min phase"))
        {
            var minimumSwitch = toggle && !Has(name, "phase mode");
            if (minimumSwitch && on) { return null; }
            return (3, new(parameter, minimumSwitch ? "Turn it on." : "Choose minimum or zero-latency phase.",
                "Minimum phase shifts the phase a little around steep EQ moves; most voices won't show it."));
        }
        if (name is "latency" or "latency mode" || name.StartsWith("latency ", StringComparison.Ordinal))
        {
            return (4, new(parameter, "Choose its lowest setting.", QualityTrade));
        }
        if (Has(name, "oversampling", "oversample", "over sampling"))
        {
            if (atZero) { return null; }
            return (5, new(parameter, toggle ? "Turn it off." : "Turn it down, or off.",
                "Less oversampling can add harshness (aliasing) on loud, bright peaks."));
        }
        return null;
    }

    private static bool Has(string name, params string[] terms) =>
        terms.Any(term => name.Contains(term, StringComparison.Ordinal));

    /// <summary>Lower case, with dashes, underscores and runs of spaces as one space.</summary>
    private static string Normalize(string title)
    {
        var chars = title.Trim().ToLowerInvariant().Select(c => c is '-' or '_' or '.' ? ' ' : c).ToArray();
        return string.Join(' ', new string(chars).Split(' ', StringSplitOptions.RemoveEmptyEntries));
    }
}
