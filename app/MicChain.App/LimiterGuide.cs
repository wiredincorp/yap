using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// The limiter in plain words: ready-made styles, and one sentence that says
/// what the current settings do to your voice.
/// </summary>
public static class LimiterGuide
{
    /// <summary>A one-tap setting of loudness, max level and recovery together.</summary>
    public sealed record Style(string Name, float DriveDb, float CeilingDb, float ReleaseMs, string Hint);

    public static readonly IReadOnlyList<Style> Styles =
    (Style[])[
        new("Safety", 0, -1, 150, "Only catches the loudest peaks, such as a laugh or a shout"),
        new("Even", 4, -1, 120, "Evens out your voice a little and keeps it clear of clipping"),
        new("Loud", 8, -1, 80, "Loud and steady, like a streamer's voice"),
        new("Maximum", 12, -0.5f, 50, "As loud as it goes; can pump on loud words"),
    ];

    /// <summary>Recovery faster than this keeps it loud but can pump.</summary>
    public const float FastReleaseMs = 60;
    /// <summary>Recovery slower than this is smooth but leaves you quieter after a loud word.</summary>
    public const float SlowReleaseMs = 300;

    /// <summary>The style the settings match, or <c>null</c> once they are tuned by hand.</summary>
    public static Style? Match(EffectConfig value) => Styles.FirstOrDefault(style =>
        Math.Abs(value.GainDb - style.DriveDb) < 0.05f
        && Math.Abs(value.CeilingDb - style.CeilingDb) < 0.05f
        && Math.Abs(value.ReleaseMs - style.ReleaseMs) < 0.5f);

    public static EffectConfig Apply(EffectConfig value, Style style) =>
        value with { GainDb = style.DriveDb, CeilingDb = style.CeilingDb, ReleaseMs = style.ReleaseMs };

    /// <summary>What the limiter does with these settings, in one or two sentences.</summary>
    public static string Describe(EffectConfig value)
    {
        if (!value.Enabled) { return "Bypassed: your voice passes through unchanged, and loud peaks can clip."; }
        var ceiling = $"{value.CeilingDb:0.#} dB";
        var drive = Math.Abs(value.GainDb) < 0.05f
            ? $"Holds every peak under {ceiling}, so your voice never clips. Turn up Loudness to sound louder."
            : value.GainDb > 0
                ? $"Raises your voice by {value.GainDb:0.#} dB, then holds every peak under {ceiling}, so it never clips."
                : $"Lowers your voice by {-value.GainDb:0.#} dB and holds every peak under {ceiling}.";
        var recovery = value.ReleaseMs < FastReleaseMs
            ? " Fast recovery keeps it loud, but can make the level pump."
            : value.ReleaseMs > SlowReleaseMs
                ? " Slow recovery is smooth, but you stay quieter for a moment after a loud word."
                : string.Empty;
        return drive + recovery;
    }

    /// <summary>The live readout: how far the limiter is holding your voice down right now.</summary>
    public static string Holding(float reductionDb) =>
        reductionDb <= -0.1f ? $"Holding down {-reductionDb:0.#} dB" : "Under the line";
}
