using MicChain.EngineClient;

namespace MicChain.App;

internal sealed record PlaybackEqBandInfo(string Label, string FrequencyLabel, EqBand DefaultBand);

/// <summary>Quick controls share an ordinary parametric EQ with the detailed editor.
/// Leave custom EQs alone and add a flat one only on the first adjustment.</summary>
internal static class PlaybackEq
{
    public const float SliderRangeDb = 12f;

    public static readonly IReadOnlyList<PlaybackEqBandInfo> Controls =
    [
        new("Bass", "80 Hz", new() { Shape = EqShape.LowShelf, FrequencyHz = 80, Q = 0.707f }),
        new("Low mid", "250 Hz", new() { FrequencyHz = 250 }),
        new("Mid", "1 kHz", new() { FrequencyHz = 1000 }),
        new("Presence", "4 kHz", new() { FrequencyHz = 4000 }),
        new("Air", "10 kHz", new() { Shape = EqShape.HighShelf, FrequencyHz = 10000, Q = 0.707f }),
    ];

    private static readonly EqBand[] Flat = Controls.Select(c => c.DefaultBand).ToArray();

    public static int Find(IReadOnlyList<EffectConfig> effects)
    {
        int empty = -1;
        for (var i = 0; i < effects.Count; i++)
        {
            if (effects[i] is not { Kind: EffectKind.Equalizer, Bands: { } bands }) { continue; }
            if (bands.Count == 0 && empty < 0) { empty = i; }
            if (bands.Count < Flat.Length) { continue; }
            var matches = true;
            for (var j = 0; j < Flat.Length; j++)
            {
                if (bands[j].Shape != Flat[j].Shape || bands[j].FrequencyHz != Flat[j].FrequencyHz)
                {
                    matches = false;
                    break;
                }
            }
            if (matches) { return i; }
        }
        return empty;
    }

    /// <summary>Returns the quick EQ index if present, else the first custom EQ, or -1.</summary>
    public static int FindEditable(IReadOnlyList<EffectConfig> effects)
    {
        var quick = Find(effects);
        if (quick >= 0) { return quick; }
        for (var i = 0; i < effects.Count; i++)
        {
            if (effects[i].Kind == EffectKind.Equalizer) { return i; }
        }
        return -1;
    }

    public static bool HasCustomEq(IReadOnlyList<EffectConfig> effects) =>
        Find(effects) < 0 && effects.Any(e => e.Kind == EffectKind.Equalizer);

    public static IReadOnlyList<EqBand> Bands(EffectConfig? eq) =>
        eq?.Bands is { Count: > 0 } bands ? bands : Flat;

    public static bool HasAdjustment(EffectConfig? eq)
    {
        if (eq?.Bands is not { Count: >= 5 } bands) { return false; }
        for (var i = 0; i < Flat.Length; i++)
        {
            if (Math.Abs(bands[i].GainDb) >= 0.05f) { return true; }
        }
        return false;
    }

    public static EffectConfig Adjust(EffectConfig? eq, int? band, float gainDb)
    {
        var bands = Bands(eq).ToArray();
        for (var i = 0; i < Flat.Length; i++)
        {
            if (band is null || band == i)
            {
                bands[i] = bands[i] with { GainDb = Math.Clamp(gainDb, -EqLimits.MaxGainDb, EqLimits.MaxGainDb) };
            }
        }
        return (eq ?? new EffectConfig { Kind = EffectKind.Equalizer, FrequencyHz = 1000 }) with { Bands = bands };
    }
}
