using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// The compressor in plain words: ready-made styles for a voice, and makeup
/// gain worked out from the threshold and ratio.
/// </summary>
public static class CompressorGuide
{
    /// <summary>One tap sets threshold, ratio, knee, attack and release together.</summary>
    public sealed record Style(string Name, float ThresholdDb, float Ratio, float KneeDb, float AttackMs, float ReleaseMs, string Hint);

    public static readonly IReadOnlyList<Style> Styles =
    (Style[])[
        new("Gentle", -18, 2, 8, 20, 150, "Light levelling you barely hear; keeps the voice natural"),
        new("Vocal", -22, 3, 6, 8, 120, "Steady, present speech for calls and streams"),
        new("Broadcast", -26, 4, 6, 4, 80, "Close and even, like radio"),
        new("Squash", -32, 8, 3, 1, 50, "Heavy and dense; blend it in with Mix"),
        new("Peaks", -10, 10, 0, 1, 60, "Leaves the voice alone and only catches loud bursts"),
    ];

    /// <summary>The input level that makeup restores: a typical speaking peak.</summary>
    public const float SpeechLevelDb = -12;

    /// <summary>The style the settings match, or <c>null</c> once they are tuned by hand.</summary>
    public static Style? Match(EffectConfig value) => Styles.FirstOrDefault(style =>
        Math.Abs(value.ThresholdDb - style.ThresholdDb) < 0.05f
        && Math.Abs(value.Ratio - style.Ratio) < 0.05f
        && Math.Abs(value.KneeDb - style.KneeDb) < 0.05f
        && Math.Abs(value.AttackMs - style.AttackMs) < 0.05f
        && Math.Abs(value.ReleaseMs - style.ReleaseMs) < 0.5f);

    /// <summary>A style's settings, with makeup that keeps speech at the level it had.</summary>
    public static EffectConfig Apply(EffectConfig value, Style style)
    {
        var styled = value with
        {
            ThresholdDb = style.ThresholdDb,
            Ratio = style.Ratio,
            KneeDb = style.KneeDb,
            AttackMs = style.AttackMs,
            ReleaseMs = style.ReleaseMs,
        };
        return styled with { GainDb = AutoMakeup(styled) };
    }

    /// <summary>
    /// What the compressor takes off a speaking peak (<see cref="SpeechLevelDb"/>),
    /// in half-dB steps: makeup that brings speech back to the level it went in at.
    /// </summary>
    public static float AutoMakeup(EffectConfig value)
    {
        var over = SpeechLevelDb - value.ThresholdDb;
        var reduction = over > 0 ? over * (1 - 1 / Math.Max(1, value.Ratio)) : 0;
        return Math.Clamp(MathF.Round(reduction * 2) / 2, 0, 24);
    }

    /// <summary>Makeup is set to what <see cref="AutoMakeup"/> gives.</summary>
    public static bool HasAutoMakeup(EffectConfig value) => Math.Abs(value.GainDb - AutoMakeup(value)) < 0.05f;
}
