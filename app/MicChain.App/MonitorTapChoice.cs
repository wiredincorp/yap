using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// The monitor setting (roadmap L3): what you hear in your headphones, against how soon you
/// hear it. The stream always gets every effect. Pure text and choices, so it is tested
/// without a window; Settings › Audio shows it under the monitor output.
/// </summary>
public static class MonitorTapChoice
{
    /// <summary>The choices, in the order the menu lists them.</summary>
    public static readonly IReadOnlyList<(MonitorTap Tap, string Label)> Choices =
    ((MonitorTap Tap, string Label)[])[
        (MonitorTap.FullChain, "Full chain"),
        (MonitorTap.SkipSlow, "Skip slow effects"),
        (MonitorTap.MicOnly, "Mic only"),
    ];

    /// <summary>The menu position of <paramref name="tap"/>.</summary>
    public static int IndexOf(MonitorTap tap)
    {
        for (var index = 0; index < Choices.Count; index++)
        {
            if (Choices[index].Tap == tap) { return index; }
        }
        return 0;
    }

    /// <summary>The choice at <paramref name="index"/>; Full chain for anything else.</summary>
    public static MonitorTap At(int index) =>
        index >= 0 && index < Choices.Count ? Choices[index].Tap : MonitorTap.FullChain;

    /// <summary>
    /// The first effect that adds delay, as the engine finds it: a plugin that is on, loaded,
    /// running and reports latency, or noise suppression in inline mode. Its name, and the delay of it and every effect after it:
    /// what "Skip slow effects" takes out of the monitor. Null when no effect adds delay.
    /// </summary>
    public static (string Name, double SkippedMs)? FirstSlowEffect(ChainConfig? chain, IReadOnlyList<PluginStatus>? plugins, double? sampleRate)
    {
        if (chain is null) { return null; }
        string? name = null;
        var skipped = 0.0;
        foreach (var effect in chain.Effects)
        {
            var ms = DelayMs(effect, chain, plugins, sampleRate);
            if (name is null && ms > 0) { name = EffectName(effect); }
            if (name is not null) { skipped += ms; }
        }
        return name is null ? null : (name, skipped);
    }

    /// <summary>The delay every effect adds together: what "Mic only" takes out of the monitor.</summary>
    public static double ChainDelayMs(ChainConfig? chain, IReadOnlyList<PluginStatus>? plugins, double? sampleRate) =>
        chain is null ? 0 : chain.Effects.Sum(effect => DelayMs(effect, chain, plugins, sampleRate));

    /// <summary>
    /// The line under the menu: what you hear with <paramref name="tap"/>, and what it trades,
    /// for the chain as it runs now.
    /// </summary>
    public static string Describe(MonitorTap tap, ChainConfig? chain, IReadOnlyList<PluginStatus>? plugins, double? sampleRate)
    {
        const string stream = " Your stream still gets every effect.";
        switch (tap)
        {
            case MonitorTap.SkipSlow:
                if (FirstSlowEffect(chain, plugins, sampleRate) is not { } slow)
                {
                    return "No effect adds delay now, so you hear every effect. When one does, you hear only the effects before it, sooner." + stream;
                }
                return $"You hear the effects before {slow.Name}, about {Ms(slow.SkippedMs)} sooner. From {slow.Name} on, effects are left out of your monitor." + stream;
            case MonitorTap.MicOnly:
                var all = ChainDelayMs(chain, plugins, sampleRate);
                return (all > 0
                    ? $"You hear your mic without effects, about {Ms(all)} sooner."
                    : "You hear your mic without effects. No effect adds delay now, so it is no sooner.") + stream;
            default:
                return "You hear every effect, with the same delay as your stream. Skip slow effects or Mic only is quicker, but you hear fewer effects.";
        }
    }

    private static double DelayMs(EffectConfig effect, ChainConfig chain, IReadOnlyList<PluginStatus>? plugins, double? sampleRate)
    {
        if (effect.Kind == EffectKind.NoiseSuppression) { return NoiseGuide.DelayMs(effect, chain.Bypassed); }
        if (effect.Kind != EffectKind.Plugin || effect.Plugin is not { } plugin) { return 0; }
        var status = plugins?.FirstOrDefault(candidate => candidate.Id == plugin.Id);
        return PluginPresentation.EffectDelayMs(status, sampleRate, effect.Enabled, chain.Bypassed);
    }

    private static string EffectName(EffectConfig effect) =>
        effect.Kind == EffectKind.NoiseSuppression ? "Noise suppression"
        : effect.Plugin is { Name: var name } && !string.IsNullOrWhiteSpace(name) ? name.Trim() : "Plugin";

    private static string Ms(double ms) => DelayList.Ms(ms);
}
