using System.Globalization;
using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// The rate mismatch hint on the cable card. <paramref name="Chain"/> lists the rate at each
/// step, <paramref name="Cost"/> says what the conversions cost and <paramref name="Advice"/>
/// what the user can change in Windows. <paramref name="Switch"/> is another cable that already
/// runs at the microphone's rate on both sides: choosing it is yap's own output setting, the
/// only change yap offers to make. <paramref name="Key"/> names this combination of rates, so a
/// dismissed hint comes back when the rates change.
/// </summary>
public sealed record RateHint(string Key, string Chain, string Cost, string Advice, Cable? Switch, string Summary = "");

/// <summary>
/// Notices when the microphone, the cable yap plays into and the cable's recording side (what
/// other apps receive) run at different sample rates. Every conversion between them adds delay
/// and costs some quality. yap never changes a Windows format for this: it explains, and offers
/// a button only for its own output choice. Pure logic; the card shows it.
/// </summary>
public static class RateMatch
{
    /// <summary>The rate voice and streaming apps such as Discord and OBS work at by default.</summary>
    public const int AppRate = 48_000;

    /// <param name="streams">The engine's open streams; no hint without them, as the microphone's rate is unknown.</param>
    /// <param name="lowLatency">yap asks for the shortest output buffer, which a converted output cannot have.</param>
    /// <param name="cable">The cable yap sends to, or null when its output is not a cable.</param>
    /// <param name="cables">Every cable Windows has, to find one that already matches.</param>
    public static RateHint? Evaluate(PassthroughInfo? streams, bool lowLatency, Cable? cable, IReadOnlyList<Cable> cables)
    {
        if (streams is null || cable is null) { return null; }
        var mic = streams.Capture.SampleRate;
        var into = cable.Playback.SampleRate;
        var received = cable.Recording.SampleRate;
        if (mic <= 0 || into <= 0) { return null; }
        // A cable that copies without converting has its own "Match formats" check.
        var intoCable = mic != into;
        var insideCable = !cable.CopiesWithoutConverting && received > 0 && received != into;
        if (!intoCable && !insideCable) { return null; }

        var chain = $"Microphone {Rate(mic)} → {cable.Name} {Rate(into)}"
            + (received > 0 ? $" → other apps receive {Rate(received)}" : string.Empty);

        var cost = new List<string>();
        if (intoCable)
        {
            cost.Add($"Windows converts {Rate(mic)} to {Rate(into)} as yap's sound goes into the cable.");
            var render = streams.Render;
            if (lowLatency && !render.NativeFormat && render.SampleRate > 0 && render.PeriodFrames > 0)
            {
                var ms = render.PeriodFrames * 1000.0 / render.SampleRate;
                cost.Add($"A converted output cannot use a short buffer, so yap's output waits {ms.ToString("0.#", CultureInfo.InvariantCulture)} ms per block instead of the shortest the cable allows.");
            }
            if (render.ExclusiveFallback is not null)
            {
                cost.Add("It is also why yap's output does not run in exclusive mode.");
            }
        }
        if (insideCable)
        {
            cost.Add($"{cable.Name} converts again, from {Rate(into)} to {Rate(received)}, between its two sides.");
        }
        cost.Add("Every conversion adds a little delay and costs some quality.");

        var match = cables.FirstOrDefault(other => other != cable && other.Enabled
            && other.Playback.SampleRate == mic && other.Recording.SampleRate == mic);
        var summary = ActionSummary(streams.Capture.DeviceName, mic, cable, match);
        return new(Key(cable, mic, into, received), chain, string.Join(" ", cost), Advice(streams.Capture.DeviceName, mic, cable), match, summary);
    }

    /// <summary>One-line actionable summary shown before the user asks for technical details.</summary>
    internal static string ActionSummary(string micName, int mic, Cable cable, Cable? matchingCable)
    {
        var change = DevicesToChange(micName, mic, cable);
        if (matchingCable is not null)
        {
            return change.Count == 1
                ? $"Switch to {matchingCable.Name} ({Rate(mic)}), or set {change[0]} to {Rate(AppRate)} in Windows sound settings."
                : $"Switch to {matchingCable.Name} ({Rate(mic)}), or match devices at {Rate(AppRate)} in Windows sound settings.";
        }
        return change.Count switch
        {
            1 => $"Set {change[0]} to {Rate(AppRate)} in Windows sound settings to avoid resampling delay.",
            > 1 => $"Set your mic and {cable.Name} to {Rate(AppRate)} in Windows sound settings to avoid resampling delay.",
            _ => "Match sample rates in Windows sound settings to avoid resampling delay.",
        };
    }

    /// <summary>
    /// What to set in Windows, aiming at 48 kHz, which Discord and OBS use anyway: every step not
    /// already there. yap leaves these formats to the user.
    /// </summary>
    internal static string Advice(string micName, int mic, Cable cable)
    {
        var change = DevicesToChange(micName, mic, cable);
        var names = change.Count switch
        {
            0 => string.Empty,
            1 => change[0],
            _ => string.Join(", ", change[..^1]) + " and " + change[^1],
        };
        return change.Count == 0
            ? "yap does not change Windows formats itself."
            : $"To avoid it, set {names} to {Rate(AppRate)} in Windows sound settings (the device's properties, then its format). Discord and OBS work at {Rate(AppRate)}. yap does not change Windows formats itself.";
    }

    private static List<string> DevicesToChange(string micName, int mic, Cable cable)
    {
        var change = new List<string>();
        if (mic != AppRate) { change.Add(micName); }
        if (cable.Playback.SampleRate != AppRate) { change.Add(cable.Playback.Name); }
        if (cable.Recording.SampleRate > 0 && cable.Recording.SampleRate != AppRate && !change.Contains(cable.Recording.Name))
        {
            change.Add(cable.Recording.Name);
        }
        return change;
    }

    /// <summary>"44.1 kHz", "48 kHz".</summary>
    public static string Rate(int hz) =>
        $"{(hz / 1000.0).ToString("0.###", CultureInfo.InvariantCulture)} kHz";

    private static string Key(Cable cable, int mic, int into, int received) =>
        string.Create(CultureInfo.InvariantCulture, $"{cable.Playback.Id}|{mic}/{into}/{received}");
}
