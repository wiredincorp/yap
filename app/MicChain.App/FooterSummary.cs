using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>How a footer status button reads from the dot: on, needs attention, broken or off.</summary>
public enum FooterTone { Off, Good, Caution, Problem }

/// <summary>A footer status button's two lines and its dot.</summary>
public sealed record FooterLine(string Title, string Details, FooterTone Tone);

/// <summary>
/// What the footer's two status buttons say: the output button (where yap
/// sends its sound, and whether other apps hear it through the virtual mic)
/// and the headphone EQ button. Pure text, so both read the same in every
/// state; <c>MainWindow.Footer.cs</c> shows them.
/// </summary>
public static class FooterSummary
{
    /// <summary>
    /// The output button. The title is where the sound goes: the cable while
    /// yap feeds one, the output device otherwise. The details say whether
    /// other apps hear yap, then the stream's rate and delay.
    /// </summary>
    /// <param name="cable">The virtual cable's status; null while yap is still looking.</param>
    /// <param name="output">The output device's name ("Windows default" when it follows Windows).</param>
    /// <param name="sampleRate">The running stream's rate in Hz, or null.</param>
    /// <param name="latencyMs">The total delay, once the meters have measured it.</param>
    public static FooterLine Output(bool connected, CableStatus? cable, string output, AudioStatus status, int? sampleRate, double? latencyMs)
    {
        var (mic, tone) = cable switch
        {
            { Working: true } => ("Virtual mic on", FooterTone.Good),
            { Stage: CableStage.Routed } => ("Check virtual mic", FooterTone.Caution),
            _ => ("Virtual mic off", FooterTone.Off),
        };
        var title = cable is { Stage: CableStage.Routed, Cable: { } routed } ? routed.Name : output;
        var stream = !connected ? "Engine disconnected"
            : status == AudioStatus.Running && sampleRate is { } rate
                ? latencyMs is { } ms ? $"{Rate(rate)} · {ms:0} ms" : Rate(rate)
            : status == AudioStatus.Recovering ? "Reconnecting…"
            : "Audio stopped";
        return new(title, connected ? $"{mic} · {stream}" : stream, connected ? tone : FooterTone.Off);
    }

    /// <summary>"88.2 kHz", "48 kHz".</summary>
    public static string Rate(int sampleRate) => $"{sampleRate / 1000.0:0.#} kHz";

    /// <summary>The headphone EQ button: its state, then the route (source → headphones) or what it needs.</summary>
    public static FooterLine Headphones(HeadphoneGuidance guidance)
    {
        var tone = guidance.Tone switch
        {
            HeadphoneTone.Good => FooterTone.Good,
            HeadphoneTone.Caution => FooterTone.Caution,
            HeadphoneTone.Problem => FooterTone.Problem,
            _ => FooterTone.Off,
        };
        return guidance.Stage switch
        {
            HeadphoneStage.Disconnected => new("Headphone EQ", "Engine disconnected", tone),
            HeadphoneStage.Unsupported => new("Headphone EQ", "Needs a newer engine", tone),
            HeadphoneStage.NotSetUp => new("Set up headphone EQ", "Needs a spare virtual cable", tone),
            HeadphoneStage.Off => new("Headphone EQ off", guidance.Route ?? "Off", tone),
            HeadphoneStage.Starting => new("Headphone EQ starting…", guidance.Route ?? "Starting…", tone),
            HeadphoneStage.Failed => new("Headphone EQ not working", guidance.Route ?? "Not working", tone),
            // On, but only apps sent to the cable come through: the dot is amber and the tooltip says why.
            _ => new("Headphone EQ on", guidance.Route ?? "On", tone),
        };
    }

    /// <summary>
    /// The output choices that are not a virtual cable's playback side: cables
    /// are offered as the virtual microphone instead, with the routing that
    /// goes with them (<see cref="CableRouting"/>).
    /// </summary>
    public static IReadOnlyList<T> Playback<T>(IEnumerable<T> choices, Func<T, string?> id, IReadOnlyList<Cable> cables) =>
        choices.Where(choice => id(choice) is not { } device || CableSetup.InUse(cables, device) is null).ToList();
}
