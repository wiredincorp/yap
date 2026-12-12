using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// The voice-aware gate in plain words: the choice between a gate that opens
/// for any loud sound and one that opens only for a voice, where its voice
/// check comes from, and what it trades.
/// </summary>
public static class GateGuide
{
    /// <summary>The engine capability that adds the voice-aware gate.</summary>
    public const string Capability = "chain.voiceGate.v1";

    /// <summary>Where a voice-aware gate hears whether someone is talking.</summary>
    public enum VoiceCheck
    {
        /// <summary>Noise suppression earlier in the chain already listens; this costs nothing more.</summary>
        Suppressor,
        /// <summary>No noise suppression runs before the gate, so it runs its own copy of the voice check.</summary>
        Own,
    }

    /// <summary>One way the gate may open.</summary>
    public sealed record Mode(string Name, bool VoiceAware, string Hint);

    public static readonly IReadOnlyList<Mode> Modes =
    (Mode[])[
        new("Any sound", false, "Opens for anything louder than the threshold"),
        new("Voice only", true, "Looks for speech. After a pause it can take about 20 ms to open. Place noise suppression first to share its speech detection."),
    ];

    /// <summary>
    /// Whether the gate's editor shows the choice: on the mic and voice-channel
    /// chains of an engine that runs it. A gate that already has it on always
    /// shows it, so it can be turned off.
    /// </summary>
    public static bool Offered(bool voiceChain, IReadOnlyCollection<string>? capabilities, EffectConfig gate) =>
        gate.VoiceAware || (voiceChain && capabilities?.Contains(Capability) == true);

    /// <summary>
    /// Where the gate at <paramref name="index"/> hears the voice, by the
    /// engine's rule: from the nearest noise suppression that is on before it,
    /// or else from its own voice check.
    /// </summary>
    public static VoiceCheck CheckFor(IReadOnlyList<EffectConfig> chain, int index) =>
        chain.Take(Math.Clamp(index, 0, chain.Count)).Any(e => e.Kind == EffectKind.NoiseSuppression && e.Enabled)
            ? VoiceCheck.Suppressor
            : VoiceCheck.Own;

    /// <summary>
    /// What the voice check adds to the gate's description, with a leading
    /// space; empty for a gate that opens for any sound.
    /// </summary>
    public static string Describe(EffectConfig gate, VoiceCheck check)
    {
        if (!gate.VoiceAware) { return ""; }
        return " It also listens for speech. After a pause the beginning of a word may sound softer."
            + (check == VoiceCheck.Suppressor ? " Uses noise suppression’s speech detection." : " Uses its own speech detection.");
    }
}
