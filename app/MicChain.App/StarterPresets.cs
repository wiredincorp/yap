using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// Chains that come with yap, for a good start before any preset is saved.
/// They use only built-in effects, so they work without plugins, and they
/// are never written to the preset folder: saving one keeps a copy of your own.
/// </summary>
public static class StarterPresets
{
    public sealed record Starter(string Name, string Description, ChainConfig Chain);

    private static EffectConfig HighPass(float hz, float slope) =>
        new() { Kind = EffectKind.HighPass, FrequencyHz = hz, SlopeDb = slope, Q = 0.707f };

    private static EffectConfig Gate(float threshold, float range, float hold, float release) =>
        new() { Kind = EffectKind.Gate, ThresholdDb = threshold, RangeDb = range, AttackMs = 1, HoldMs = hold, ReleaseMs = release };

    private static EffectConfig Eq(params EqBand[] bands) =>
        new() { Kind = EffectKind.Equalizer, FrequencyHz = 1000, Bands = bands };

    private static EqBand Bell(float hz, float gain, float q) => new() { Shape = EqShape.Bell, FrequencyHz = hz, GainDb = gain, Q = q };

    private static EqBand Shelf(EqShape shape, float hz, float gain) => new() { Shape = shape, FrequencyHz = hz, GainDb = gain, Q = 0.707f };

    /// <summary>A bell that only turns down sibilance when it gets loud: a de-esser.</summary>
    private static EqBand DeEss(float hz, float range, float threshold) =>
        new() { Shape = EqShape.Bell, FrequencyHz = hz, GainDb = 0, Q = 2, RangeDb = range, ThresholdDb = threshold };

    private static EffectConfig Compressor(CompressorGuide.Style style, float mix = 100) =>
        CompressorGuide.Apply(new EffectConfig { Kind = EffectKind.Compressor, Mix = mix }, style);

    private static EffectConfig Limiter(float drive, float ceiling, float release) =>
        new() { Kind = EffectKind.Limiter, GainDb = drive, CeilingDb = ceiling, ReleaseMs = release };

    private static CompressorGuide.Style Style(string name) => CompressorGuide.Styles.First(s => s.Name == name);

    private static ChainConfig Chain(params EffectConfig[] effects) => new(false, effects);

    /// <summary>"Start fresh" first: an empty chain is where every other one begins.</summary>
    public static readonly IReadOnlyList<Starter> All =
    (Starter[])[
        new("Start fresh", "An empty chain: add effects yourself", Chain()),
        new("Clean voice", "Rumble removed, a little warmth and presence, gentle levelling",
            Chain(
                HighPass(80, 12),
                Eq(Bell(300, -2, 1), Bell(3500, 2, 0.9f)),
                Compressor(Style("Gentle")),
                Limiter(0, -1, 150))),
        new("Broadcast", "Close, warm and even, like a radio host",
            Chain(
                HighPass(90, 18),
                Gate(-50, -20, 60, 150),
                Eq(Shelf(EqShape.LowShelf, 120, 2), Bell(350, -3, 1.2f), Bell(4000, 3, 0.9f), Shelf(EqShape.HighShelf, 10000, 2), DeEss(6500, -6, -32)),
                Compressor(Style("Broadcast")),
                Limiter(4, -1, 120))),
        new("Podcast", "Natural and clear for long talks, with soft sibilance",
            Chain(
                HighPass(70, 12),
                Eq(Bell(250, -2, 1), Bell(5000, 1.5f, 0.8f), DeEss(6000, -5, -30)),
                Compressor(Style("Vocal")),
                Limiter(2, -1.5f, 150))),
        new("Noisy room", "Removes fans and hum while you talk, and keeps keyboards out between words",
            Chain(
                HighPass(100, 24),
                new() { Kind = EffectKind.NoiseSuppression },
                Gate(-40, -100, 80, 150),
                Eq(Bell(400, -2, 1), Bell(3000, 2, 1), DeEss(6500, -6, -30)),
                Compressor(Style("Vocal")),
                Limiter(4, -1, 120))),
        new("Game chat", "Cuts through game audio: thin lows, forward mids, loud and steady",
            Chain(
                HighPass(120, 24),
                Gate(-45, -30, 60, 120),
                Eq(Bell(2500, 3, 0.8f), Shelf(EqShape.HighCut, 12000, 0) with { SlopeDb = 12 }),
                Compressor(Style("Broadcast")),
                Limiter(8, -1, 80))),
    ];
}
