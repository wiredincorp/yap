using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// Noise suppression in plain words: one-tap strengths, and one sentence that
/// says what the current setting does to your room.
/// </summary>
public static class NoiseGuide
{
    /// <summary>A one-tap limit on how much noise is taken away.</summary>
    public sealed record Strength(string Name, float RangeDb, string Hint);

    public static readonly IReadOnlyList<Strength> Strengths =
    (Strength[])[
        new("Light", -12, "Turns noise down 12 dB and keeps a little of the room, so your voice sounds most natural"),
        new("Medium", -24, "Turns noise down 24 dB, enough for most fans and computers"),
        new("Full", -100, "Removes all the noise it can"),
    ];

    /// <summary>The engine capability that adds noise suppression.</summary>
    public const string Capability = "chain.noiseSuppression.v1";

    /// <summary>
    /// Whether Add effect offers a built-in: noise suppression is for the mic
    /// chain only, and needs an engine new enough to run it.
    /// </summary>
    public static bool Offered(EffectKind kind, bool headphones, IReadOnlyCollection<string>? capabilities) =>
        kind != EffectKind.NoiseSuppression || (!headphones && capabilities?.Contains(Capability) == true);

    /// <summary>What noise suppression does with these settings, under its level view.</summary>
    public static string Describe(EffectConfig value)
    {
        if (!value.Enabled) { return "Bypassed: your voice and the room pass through unchanged."; }
        const string Orange = " Orange is the noise being taken away. It adds no delay.";
        if (value.RangeDb > -0.5f) { return "Set to remove nothing, so your voice passes unchanged. Turn up Most removed to lower the noise."; }
        return value.RangeDb <= -99.5f
            ? "Removes steady noise like fans, hum and air conditioning, while you talk and between words." + Orange
            : $"Turns steady noise down by up to {-value.RangeDb:0} dB, so a little of the room stays and your voice sounds natural." + Orange;
    }

    /// <summary>The live readout: how much noise is being taken away right now.</summary>
    public static string Removing(bool enabled, float reductionDb) =>
        !enabled ? "Bypassed" : reductionDb <= -1f ? $"Removing {-reductionDb:0} dB" : "Letting your voice through";
}
