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

    /// <summary>The engine capability that adds inline mode.</summary>
    public const string InlineCapability = "chain.noiseSuppression.inline.v1";

    /// <summary>The engine capability that adds High quality mode (DeepFilterNet).</summary>
    public const string HighQualityCapability = "chain.noiseSuppression.highQuality.v1";

    /// <summary>
    /// A choice of how noise suppression trades delay and CPU for removal. The engine
    /// reports each mode's exact delay at the running rate.
    /// </summary>
    public sealed record Mode(string Name, bool Inline, string Hint, bool HighQuality = false)
    {
        /// <summary>The effect set to this mode.</summary>
        public EffectConfig Apply(EffectConfig value) => value with { Inline = Inline, HighQuality = HighQuality };

        /// <summary>Whether the effect runs in this mode. High quality wins over inline.</summary>
        public bool Matches(EffectConfig value) =>
            HighQuality ? value.HighQuality : !value.HighQuality && value.Inline == Inline;
    }

    /// <summary>No delay first: it is the default and the safe choice for anyone who monitors.</summary>
    public static readonly IReadOnlyList<Mode> Modes =
    (Mode[])[
        new("No delay", false, "Adds no delay, so what you hear of yourself stays in time. A little less noise is removed just after each word"),
        new("More removal · +20 ms", true, "Inline: removes more noise just after each word and keeps word starts whole, but your voice reaches everyone about 20 ms later, and your monitor too unless Monitor hears skips slow effects. Best if you don't listen to yourself"),
        new("High quality · +55 ms", false, "DeepFilterNet: better at noise that overlaps your voice, such as hiss, but it uses more CPU (about 2.5% of one core, against 1%) and your voice reaches everyone about 55 ms later, and your monitor too unless Monitor hears skips slow effects. Try it if the other modes leave too much noise", HighQuality: true),
    ];

    /// <summary>
    /// The modes the editor offers: each needs its engine capability, and a mode the
    /// effect is already in stays, so it can be changed back. Without inline mode
    /// there is no choice to make, and the list is empty.
    /// </summary>
    public static IReadOnlyList<Mode> ModesFor(IReadOnlyCollection<string>? capabilities, EffectConfig value)
    {
        if (!InlineOffered(capabilities, value)) { return []; }
        var highQuality = value.HighQuality || capabilities?.Contains(HighQualityCapability) == true;
        return Modes.Where(mode => !mode.HighQuality || highQuality).ToList();
    }

    /// <summary>
    /// Whether the editor offers the delay choice: the engine must run inline
    /// mode. A chain already set to inline or High quality still shows it, so it can be turned off.
    /// </summary>
    public static bool InlineOffered(IReadOnlyCollection<string>? capabilities, EffectConfig value) =>
        value.Inline || value.HighQuality || capabilities?.Contains(InlineCapability) == true;

    /// <summary>The chain row's summary: the strength, and the mode when it isn't No delay. The row's delay mark shows the delay.</summary>
    public static string Summary(EffectConfig value) =>
        (value.RangeDb <= -99.5f ? "Full" : $"Up to {-value.RangeDb:0} dB")
        + (value.HighQuality ? " · High quality" : value.Inline ? " · More removal" : string.Empty);

    /// <summary>The delay inline mode adds, as the engine counts it at 48 kHz (960 samples).</summary>
    public const double InlineDelayMs = 20;

    /// <summary>The delay High quality mode adds, as the engine counts it at 48 kHz (2640 samples).</summary>
    public const double HighQualityDelayMs = 55;

    /// <summary>
    /// The delay a noise suppressor adds while audio passes through it: High quality's
    /// 55 ms, inline mode's 20 ms, or none. Off, or in a bypassed chain, it adds nothing.
    /// </summary>
    public static double DelayMs(EffectConfig value, bool chainBypassed) =>
        value is not { Kind: EffectKind.NoiseSuppression, Enabled: true } || chainBypassed ? 0
        : value.HighQuality ? HighQualityDelayMs
        : value.Inline ? InlineDelayMs
        : 0;

    /// <summary>
    /// Whether Add effect offers a built-in: noise suppression is for the mic
    /// chain only, and needs an engine new enough to run it.
    /// </summary>
    public static bool Offered(EffectKind kind, bool headphones, IReadOnlyCollection<string>? capabilities) =>
        kind != EffectKind.NoiseSuppression || (!headphones && capabilities?.Contains(Capability) == true);

    /// <summary>What the Ctrl+K toggle does to the mic chain.</summary>
    public enum ToggleAction { Add, TurnOn, TurnOff }

    /// <summary>
    /// Off while every noise suppressor in the chain is on; otherwise on, which
    /// switches on the ones that are off or adds one when there is none.
    /// </summary>
    public static ToggleAction Toggle(IEnumerable<EffectConfig> chain)
    {
        var suppressors = chain.Where(e => e.Kind == EffectKind.NoiseSuppression).ToList();
        return suppressors.Count == 0 ? ToggleAction.Add
            : suppressors.All(e => e.Enabled) ? ToggleAction.TurnOff : ToggleAction.TurnOn;
    }

    /// <summary>The toggle's title and detail in Ctrl+K.</summary>
    public static (string Title, string Detail) ToggleText(ToggleAction action) => action switch
    {
        ToggleAction.TurnOff => ("Turn noise suppression off", "Hear the room as it is"),
        ToggleAction.TurnOn => ("Turn noise suppression on", "Switch the noise suppressor in your chain back on"),
        _ => ("Turn noise suppression on", "Add it to your mic chain at full strength"),
    };

    /// <summary>What noise suppression does with these settings, under its level view.</summary>
    public static string Describe(EffectConfig value)
    {
        if (!value.Enabled) { return "Bypassed: your voice and the room pass through unchanged."; }
        var orange = " Orange is the noise being taken away." + (value.HighQuality
            ? " High quality: DeepFilterNet removes more of the noise under your voice, for more CPU, and your voice is about 55 ms later."
            : value.Inline
            ? " Inline: your voice is about 20 ms later, for more removal around words."
            : " It adds no delay.");
        if (value.RangeDb > -0.5f) { return "Set to remove nothing, so your voice passes unchanged. Turn up Most removed to lower the noise."; }
        return value.RangeDb <= -99.5f
            ? "Removes steady noise like fans, hum and air conditioning, while you talk and between words." + orange
            : $"Turns steady noise down by up to {-value.RangeDb:0} dB, so a little of the room stays and your voice sounds natural." + orange;
    }

    /// <summary>The live readout: how much noise is being taken away right now.</summary>
    public static string Removing(bool enabled, float reductionDb) =>
        !enabled ? "Bypassed" : reductionDb <= -1f ? $"Removing {-reductionDb:0} dB" : "Letting your voice through";
}
