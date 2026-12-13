using System.Globalization;
using System.Text.Json;

namespace MicChain.App;

/// <summary>One side of a virtual audio cable, as Windows reports it.</summary>
/// <param name="LevelDb">Endpoint volume in dB, or null when it could not be read (for example while turned off).</param>
public sealed record CableEndpoint(string Id, string Name, bool Playback, bool Enabled, int SampleRate, int Channels,
    float? LevelDb = null, float LevelMinDb = 0, float LevelMaxDb = 0, bool Muted = false)
{
    /// <summary>The level at which the endpoint passes sound through unchanged.</summary>
    public float NormalLevelDb => Math.Clamp(0, LevelMinDb, Math.Max(LevelMinDb, LevelMaxDb));
}

/// <summary>
/// A virtual cable: what yap plays into <see cref="Playback"/> comes out of
/// <see cref="Recording"/>, which other apps select as their microphone.
/// </summary>
/// <param name="CopiesWithoutConverting">The cable needs the same format on both sides.</param>
public sealed record Cable(string Name, CableEndpoint Playback, CableEndpoint Recording, bool CopiesWithoutConverting)
{
    public bool Enabled => Playback.Enabled && Recording.Enabled;
    public bool FormatsMatch => Playback.SampleRate == Recording.SampleRate && Playback.Channels == Recording.Channels;
}

public enum CableStage { NoCable, TurnedOff, Ready, Routed }

public enum CableAction { None, GetCable, Use, MatchFormats, ResetLevels, Unmute, Start, ChooseInput }

/// <summary>Where the "Discord can hear you" check stands.</summary>
public enum Hearing { Listening, Heard, NotHeard, NeedsSound }

/// <summary>One line of the setup checklist; a failed check names the action that repairs it.</summary>
public sealed record CableCheck(bool Ok, string Text, CableAction Fix = CableAction.None, string? FixLabel = null);

public sealed record CableStatus(CableStage Stage, Cable? Cable, string Summary, IReadOnlyList<CableCheck> Checks,
    CableAction Primary = CableAction.None, string? PrimaryLabel = null)
{
    /// <summary>Other apps receive yap's processed sound right now.</summary>
    public bool Working => Stage == CableStage.Routed && Checks.All(check => check.Ok);
}

/// <summary>
/// Finds installed virtual cables and decides what stands between the user and
/// a working microphone in other apps. Pure logic: Windows access lives in
/// <c>WindowsAudioEndpoints</c>, the engine in <c>MainWindow</c>.
/// </summary>
public static class CableSetup
{
    private const StringComparison IgnoreCase = StringComparison.OrdinalIgnoreCase;

    /// <summary>
    /// Whether a Windows device name belongs to a plain loopback cable. Mixers
    /// such as VoiceMeeter are left out: they pass sound only while their own
    /// app runs and is routed.
    /// </summary>
    public static bool IsCableDevice(string device, out bool copiesWithoutConverting)
    {
        // Steam's cable hands samples across untouched, so its two sides must agree.
        // (Steam Streaming Speakers is not a cable: its "Internal AUX Jack" stays
        // silent while sound plays into its speakers.)
        copiesWithoutConverting = device.Contains("Steam Streaming Microphone", IgnoreCase);
        if (copiesWithoutConverting) { return true; }
        if (device.Contains("VoiceMeeter", IgnoreCase)) { return false; }
        return (device.Contains("VB-Audio", IgnoreCase) && device.Contains("Cable", IgnoreCase))
            || device.Contains("Virtual Audio Cable", IgnoreCase)
            || device.Contains("Virtual Cable", IgnoreCase);
    }

    /// <summary>Splits "Speakers (Steam Streaming Microphone)" into its endpoint label and device name.</summary>
    public static (string Label, string Device) SplitName(string name)
    {
        name = name.Trim();
        if (!name.EndsWith(')')) { return (name, string.Empty); }
        var depth = 0;
        for (var i = name.Length - 1; i >= 0; i--)
        {
            if (name[i] == ')') { depth++; }
            else if (name[i] == '(' && --depth == 0)
            {
                return (name[..i].TrimEnd(), name[(i + 1)..^1].Trim());
            }
        }
        return (name, string.Empty);
    }

    /// <summary>Pairs playback and recording endpoints that belong to the same cable device.</summary>
    public static IReadOnlyList<Cable> FindCables(IEnumerable<CableEndpoint> endpoints)
    {
        var cables = new List<Cable>();
        var groups = endpoints
            .Select(endpoint => (Endpoint: endpoint, Parts: SplitName(endpoint.Name)))
            .Where(item => item.Parts.Device.Length > 0)
            .GroupBy(item => item.Parts.Device, StringComparer.OrdinalIgnoreCase);
        foreach (var group in groups)
        {
            if (!IsCableDevice(group.Key, out var copies)) { continue; }
            var playback = group.Where(item => item.Endpoint.Playback).ToList();
            var recording = group.Where(item => !item.Endpoint.Playback).ToList();
            var device = DisplayName(group.Key);
            if (playback.Count == 1 && recording.Count == 1)
            {
                cables.Add(new Cable(device, playback[0].Endpoint, recording[0].Endpoint, copies));
                continue;
            }
            // Several lines on one device ("Line 1", "Line 2"): the labels match across sides.
            foreach (var side in playback)
            {
                var other = recording.FirstOrDefault(item => item.Parts.Label.Equals(side.Parts.Label, IgnoreCase));
                if (other.Endpoint is not null)
                {
                    cables.Add(new Cable($"{device} · {side.Parts.Label}", side.Endpoint, other.Endpoint, copies));
                }
            }
        }
        return cables
            .OrderByDescending(cable => cable.Enabled)
            .ThenBy(cable => cable.Name, StringComparer.CurrentCultureIgnoreCase)
            .ToList();
    }

    /// <summary>The cable yap already sends to, else the one the user picked, else the first usable one.</summary>
    public static Cable? Choose(IReadOnlyList<Cable> cables, string? renderDeviceId, string? preferredPlaybackId = null) =>
        cables.FirstOrDefault(cable => SameId(cable.Playback.Id, renderDeviceId))
        ?? cables.FirstOrDefault(cable => SameId(cable.Playback.Id, preferredPlaybackId))
        ?? cables.FirstOrDefault();

    /// <summary>The cable yap sends to now, or null when its output is not a cable.</summary>
    public static Cable? InUse(IReadOnlyList<Cable> cables, string? renderDeviceId) =>
        cables.FirstOrDefault(cable => SameId(cable.Playback.Id, renderDeviceId));

    /// <summary>
    /// How a cable is offered in a switcher: what choosing it does, and the
    /// microphone other apps then select.
    /// </summary>
    public static string Describe(Cable cable, string? renderDeviceId) =>
        SameId(cable.Playback.Id, renderDeviceId) ? $"In use. Other apps choose {cable.Recording.Name}."
        : cable.Enabled ? $"Other apps would choose {cable.Recording.Name}."
        : $"Turned off in Windows; yap turns it on. Other apps would choose {cable.Recording.Name}.";

    /// <summary>The label of the button that sends yap to a cable it does not use yet.</summary>
    public static string SwitchLabel(Cable cable, bool usingAnotherCable) =>
        !cable.Enabled ? "Turn on and use" : usingAnotherCable ? "Switch to this" : "Use instead";

    /// <param name="inputDeviceId">The microphone yap listens to (Windows default resolved), or null when unknown.</param>
    /// <param name="audioProblem">Why audio cannot run right now, such as an unplugged input; null when it runs.</param>
    public static CableStatus Evaluate(Cable? cable, string? renderDeviceId, bool running, bool muted,
        string? inputDeviceId = null, string? audioProblem = null)
    {
        if (cable is null)
        {
            return new(CableStage.NoCable, null,
                "A virtual cable gives Discord and OBS a microphone that carries your processed sound.",
                [], CableAction.GetCable, "Set up a cable");
        }
        if (!SameId(cable.Playback.Id, renderDeviceId) || !cable.Enabled)
        {
            return cable.Enabled
                ? new(CableStage.Ready, cable,
                    $"{cable.Name} can carry your processed sound to other apps. Your own microphone stays selected as yap's Input.",
                    [], CableAction.Use, "Connect to other apps")
                : new(CableStage.TurnedOff, cable,
                    $"{cable.Name} is installed but turned off in Windows sound settings. yap can turn it on and use it to carry your processed sound to other apps.",
                    [], CableAction.Use, "Turn on and use this cable");
        }

        var checks = new List<CableCheck>
        {
            !running ? new(false, "Audio is stopped", CableAction.Start, "Start")
            // "Recovering" counts as running, but nothing reaches the cable until the device is back.
            : audioProblem is not null ? (MissingDevice(audioProblem), StuckDevice(audioProblem)) switch
            {
                ({ } device, _) => new(false, $"{device} is not available, so other apps hear nothing. yap carries on when it is plugged back in, or choose another input",
                    CableAction.ChooseInput, "Choose input"),
                (_, { } stuck) => new(false, $"{stuck.Name} keeps stopping, so other apps hear nothing. {StuckAdvice}",
                    stuck.IsInput ? CableAction.ChooseInput : CableAction.None, stuck.IsInput ? "Choose input" : null),
                _ => new(false, $"Audio cannot run ({audioProblem}), so other apps hear nothing", CableAction.ChooseInput, "Choose input"),
            }
            : new(true, "Audio is running"),
            muted ? new(false, "yap is muted, so other apps hear silence", CableAction.Unmute, "Unmute") : new(true, "yap is unmuted"),
        };
        if (cable.CopiesWithoutConverting && cable.Playback.SampleRate > 0 && cable.Recording.SampleRate > 0)
        {
            checks.Add(cable.FormatsMatch
                ? new(true, $"Both sides of the cable use {Format(cable.Playback)}")
                : new(false, $"The cable's two sides use different formats ({Format(cable.Playback)} and {Format(cable.Recording)}), which garbles the sound",
                    CableAction.MatchFormats, "Match formats"));
        }
        if (SameId(cable.Recording.Id, inputDeviceId))
        {
            // With no other microphone (an interface unplugged), Windows default input can be the cable itself.
            checks.Add(new(false, $"yap's Input is {cable.Recording.Name}, the cable it sends to, so it would hear itself", CableAction.ChooseInput, "Choose input"));
        }        var levels = new[] { LevelProblem(cable.Playback, "playback"), LevelProblem(cable.Recording, "microphone") }
            .OfType<CableCheck>().ToList();
        checks.AddRange(levels);
        if (levels.Count == 0 && cable.Playback.LevelDb is not null && cable.Recording.LevelDb is not null)
        {
            checks.Add(new(true, "The cable's levels are normal"));
        }

        var working = checks.All(check => check.Ok);
        return new(CableStage.Routed, cable,
            working ? $"Connected to {cable.Name}. Test the signal, then select the microphone below in your app."
                : $"yap is sending to {cable.Name}, but something needs attention.",
            checks);
    }

    /// <summary>How long the hearing check listens for a voice before it asks for one.</summary>
    public static readonly TimeSpan HearingPatience = TimeSpan.FromSeconds(10);

    /// <summary>
    /// The virtual microphone signal check from two answers of the engine's cable check: the
    /// first one of this check and the latest. yap's sound found on the cable's recording side
    /// means any app recording <paramref name="microphone"/> hears it; sound that does not
    /// arrive three times running means something on the cable is off.
    /// </summary>
    public static (Hearing Verdict, string Text) JudgeHearing(MicChain.EngineClient.CableHearing first,
        MicChain.EngineClient.CableHearing latest, bool muted, TimeSpan elapsed, string microphone)
    {
        var heard = latest.Heard - Math.Min(first.Heard, latest.Heard);
        var missed = latest.Missed - Math.Min(first.Missed, latest.Missed);
        if (heard > 0)
        {
            var delay = latest.DelayMs is { } ms ? $" It arrives {ms.ToString("0", CultureInfo.InvariantCulture)} ms after your microphone picks it up." : string.Empty;
            return (Hearing.Heard, $"Your voice reaches {microphone}.{delay} Make sure Discord's input device is {microphone}.");
        }
        if (missed >= 3)
        {
            return (Hearing.NotHeard, $"yap is playing your voice into the cable, but it does not arrive on {microphone}. Check that the cable is not muted in Windows, then check again.");
        }
        if (muted) { return (Hearing.NeedsSound, "yap is muted, so there is nothing to hear. Unmute it and check again."); }
        return elapsed >= HearingPatience
            ? (Hearing.NeedsSound, "yap heard no voice to check with. Say something into your microphone and check again.")
            : (Hearing.Listening, "Listening… say something into your microphone.");
    }

    /// <summary>
    /// Whether the mixer says other apps cannot hear yap yet. It points to the
    /// card, so it waits for the engine and the card's first look at Windows,
    /// and it stays away once the route is set up or the user dismissed it.
    /// </summary>
    /// <param name="machineNoticesAllowed">
    /// False in a UI test session that did not inject cable endpoints: there the
    /// notice would depend on the machine's devices.
    /// </param>
    public static bool ShowMixerHint(bool connected, bool dismissed, bool machineNoticesAllowed, CableStatus? status) =>
        connected && !dismissed && machineNoticesAllowed && status is { Stage: not CableStage.Routed };

    /// <summary>
    /// Reads endpoints that stand in for Windows' own in a UI test session: a
    /// JSON array of <see cref="CableEndpoint"/> objects with camelCase names.
    /// </summary>
    /// <exception cref="JsonException">The text is not such an array.</exception>
    public static IReadOnlyList<CableEndpoint> ParseEndpoints(string json) =>
        JsonSerializer.Deserialize<List<CableEndpoint>>(json, new JsonSerializerOptions(JsonSerializerDefaults.Web))
        ?? throw new JsonException("Expected an array of cable endpoints, not null.");

    /// <summary>
    /// The device named in the engine's "failed to open '&lt;name&gt;': …" error,
    /// which is what an unplugged interface produces; null for other errors.
    /// </summary>
    public static string? MissingDevice(string audioProblem)
    {
        const string prefix = "failed to open '";
        var end = audioProblem.StartsWith(prefix, IgnoreCase) ? audioProblem.IndexOf("':", prefix.Length, StringComparison.Ordinal) : -1;
        return end > prefix.Length ? audioProblem[prefix.Length..end] : null;
    }

    /// <summary>What to do about a stuck device, whatever its driver.</summary>
    public const string StuckAdvice = "Unplug it and plug it back in, or switch it off and on, and yap starts again by itself";

    /// <summary>
    /// The device named in the engine's "the input device '&lt;name&gt;' keeps stopping…"
    /// error: it stopped responding again and again soon after starting, so its
    /// driver is stuck. Null for other errors.
    /// </summary>
    public static (string Name, bool IsInput)? StuckDevice(string audioProblem)
    {
        foreach (var (prefix, input) in new[] { ("the input device '", true), ("the output device '", false) })
        {
            var end = audioProblem.StartsWith(prefix, StringComparison.Ordinal)
                ? audioProblem.IndexOf("' keeps stopping", prefix.Length, StringComparison.Ordinal) : -1;
            if (end > prefix.Length) { return (audioProblem[prefix.Length..end], input); }
        }
        return null;
    }

    /// <summary>"48 kHz stereo", "44.1 kHz mono".</summary>
    public static string Format(CableEndpoint endpoint)
    {
        var rate = (endpoint.SampleRate / 1000.0).ToString("0.###", CultureInfo.InvariantCulture);
        var layout = endpoint.Channels switch { 1 => "mono", 2 => "stereo", var count => $"{count} channels" };
        return $"{rate} kHz {layout}";
    }

    private static CableCheck? LevelProblem(CableEndpoint endpoint, string side)
    {
        if (endpoint.LevelDb is not { } level) { return null; }
        if (endpoint.Muted)
        {
            return new(false, $"The cable's {side} side is muted in Windows", CableAction.ResetLevels, "Unmute");
        }
        var difference = level - endpoint.NormalLevelDb;
        // A boost distorts at once; a small cut may be deliberate.
        if (difference > 0.5f)
        {
            return new(false, $"The cable's {side} level is {difference.ToString("0.#", CultureInfo.InvariantCulture)} dB too high, which distorts your voice",
                CableAction.ResetLevels, "Reset level");
        }
        if (difference < -6f)
        {
            return new(false, $"The cable's {side} level is {(-difference).ToString("0.#", CultureInfo.InvariantCulture)} dB too low, which makes you quiet",
                CableAction.ResetLevels, "Reset level");
        }
        return null;
    }

    /// <summary>Windows numbers duplicate devices ("2- VB-Audio Virtual Cable"); the number means nothing to the user.</summary>
    private static string DisplayName(string device)
    {
        var dash = device.IndexOf("- ", StringComparison.Ordinal);
        return dash > 0 && device[..dash].All(char.IsAsciiDigit) ? device[(dash + 2)..] : device;
    }

    private static bool SameId(string id, string? other) => other is not null && id.Equals(other, IgnoreCase);
}
