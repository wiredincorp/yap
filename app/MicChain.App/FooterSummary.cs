using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>How a footer status button reads from the dot: on, needs attention, broken or off.</summary>
public enum FooterTone { Off, Good, Caution, Problem }

/// <summary>A footer status button's two lines and its dot.</summary>
public sealed record FooterLine(string Title, string Details, FooterTone Tone);

/// <summary>
/// What the footer's status buttons say, grouped by what each one targets:
/// the microphone (the device and the channels in use), the virtual mic
/// (where other apps hear yap), the output (where you hear it, with the
/// stream's delay and rate) and headphone EQ. Pure text, so each reads the
/// same in every state; <c>MainWindow.Footer.cs</c> shows them.
/// </summary>
public static class FooterSummary
{
    /// <summary>
    /// Splits a Windows endpoint name into the device and the endpoint on it:
    /// "Line 1/2 (2- Audient EVO8)" is the endpoint "Line 1/2" of the device
    /// "Audient EVO8". Windows' renumbering prefix ("2- ") is dropped. A name
    /// without a trailing bracket is the device alone.
    /// </summary>
    public static (string Device, string? Endpoint) SplitName(string name)
    {
        var text = name.Trim();
        if (!text.EndsWith(')')) { return (text, null); }
        // The bracket that opens the last group, allowing brackets inside it ("Realtek(R) Audio").
        var depth = 0;
        for (var i = text.Length - 1; i >= 0; i--)
        {
            if (text[i] == ')') { depth++; }
            else if (text[i] == '(' && --depth == 0)
            {
                var endpoint = text[..i].Trim();
                var device = StripNumber(text[(i + 1)..^1].Trim());
                if (endpoint.Length == 0 || device.Length == 0) { return (text, null); }
                return (device, endpoint);
            }
        }
        return (text, null);

        static string StripNumber(string device)
        {
            var dash = device.IndexOf("- ", StringComparison.Ordinal);
            return dash > 0 && device[..dash].All(char.IsAsciiDigit) ? device[(dash + 2)..].Trim() : device;
        }
    }

    /// <summary>
    /// The microphone button. The title is the device ("Audient EVO8"); the
    /// details show the endpoint/channels or bundled virtual mic status when provided.
    /// </summary>
    /// <param name="input">The input's endpoint name, as Windows names it.</param>
    /// <param name="channels">The input channel choice in use, or null when the input has one channel or the engine cannot choose.</param>
    /// <param name="cable">Optional virtual cable status bundled into the microphone dropdown.</param>
    public static FooterLine Microphone(bool connected, string input, InputChannelChoice? channels, CableStatus? cable = null)
    {
        var (device, endpoint) = SplitName(input);
        var parts = new List<string>();
        if (endpoint is not null) { parts.Add(endpoint); }
        if (channels is not null) { parts.Add(ChannelText(channels)); }
        if (cable is null)
        {
            var plain = !connected ? "Engine disconnected" : parts.Count > 0 ? string.Join(" · ", parts) : "Microphone";
            return new(device, plain, FooterTone.Off);
        }
        var tone = VirtualMic(connected, cable).Tone;
        if (!connected) { return new(device, "Engine disconnected", FooterTone.Off); }
        var details = cable switch
        {
            { Stage: CableStage.Routed, Working: false } => "Check virtual mic",
            { Working: true } => (channels is not null ? ChannelText(channels) : endpoint) is { } extra
                ? $"Virtual mic on · {extra}"
                : "Virtual mic on",
            _ => parts.Count > 0
                ? string.Join(" · ", parts)
                : cable.Stage == CableStage.NoCable ? "No virtual mic" : "Virtual mic off",
        };
        return new(device, details, tone);
    }

    /// <summary>
    /// The headphones dropdown button: monitor/listening device over whether
    /// self-monitoring is on (with MON level percent) or direct output is used.
    /// </summary>
    public static FooterLine Listening(bool connected, string output, bool monitoring, bool cableOutput, float? monitorLevel)
    {
        var (device, endpoint) = SplitName(output);
        var title = endpoint ?? device;
        if (!connected) { return new(title, "Engine disconnected", FooterTone.Off); }
        if (monitoring)
        {
            var percent = monitorLevel is { } level ? $" · {ChannelStrips.MixPercent(level):0}%" : string.Empty;
            return new(title, $"Monitor on{percent}", FooterTone.Good);
        }
        return new(title, cableOutput ? "Monitor off" : "Direct output", FooterTone.Off);
    }

    /// <summary>Plain visible latency indicator: milliseconds while running, else concise state.</summary>
    public static FooterLine Latency(bool connected, AudioStatus status, int? sampleRate, double? latencyMs)
    {
        var (value, tone) = !connected ? ("Offline", FooterTone.Off)
            : status == AudioStatus.Recovering ? ("Reconnecting", FooterTone.Caution)
            : status != AudioStatus.Running ? ("Idle", FooterTone.Off)
            : latencyMs is { } ms ? ($"{ms:0} ms", FooterTone.Good)
            : sampleRate is { } rate ? (Rate(rate), FooterTone.Good)
            : ("Running", FooterTone.Good);
        return new(value, "Latency", tone);
    }

    /// <summary>A channel choice in a few words: "Input 1", "Both mixed", "Stereo".</summary>
    public static string ChannelText(InputChannelChoice choice) => choice.Mode switch
    {
        InputChannels.Mono => $"Input {choice.Channel + 1}",
        InputChannels.Mix => "Inputs mixed",
        _ => "Stereo",
    };

    /// <summary>
    /// The virtual mic button: where other apps hear yap (the cable) over
    /// whether they do. With no cable yet it says what is missing.
    /// </summary>
    /// <param name="cable">The virtual cable's status; null while yap is still looking.</param>
    public static FooterLine VirtualMic(bool connected, CableStatus? cable)
    {
        var line = cable switch
        {
            null => new FooterLine("Virtual mic", "Looking for cables…", FooterTone.Off),
            { Working: true, Cable: { } on } => new(on.Name, "Virtual mic on", FooterTone.Good),
            { Stage: CableStage.Routed, Cable: { } routed } => new(routed.Name, "Check virtual mic", FooterTone.Caution),
            { Stage: CableStage.NoCable } => new("Virtual mic", "Not set up", FooterTone.Off),
            { Cable: { } off } => new(off.Name, "Virtual mic off", FooterTone.Off),
            _ => new("Virtual mic", "Virtual mic off", FooterTone.Off),
        };
        return connected ? line : line with { Details = "Engine disconnected", Tone = FooterTone.Off };
    }

    /// <summary>
    /// The output button. The title is where you hear yap (the endpoint,
    /// such as "Speakers" or "Loop-back 1/2"); the details are the stream's
    /// delay and rate, or why there are none.
    /// </summary>
    /// <param name="output">The device's name ("Windows default" when it follows Windows).</param>
    /// <param name="note">Said before the numbers, such as "Monitor off"; null for nothing.</param>
    /// <param name="sampleRate">The running stream's rate in Hz, or null.</param>
    /// <param name="latencyMs">The total delay, once the meters have measured it.</param>
    public static FooterLine Output(bool connected, string output, string? note, AudioStatus status, int? sampleRate, double? latencyMs)
    {
        var (device, endpoint) = SplitName(output);
        var (stream, tone) = !connected ? ("Engine disconnected", FooterTone.Off)
            : status == AudioStatus.Running && sampleRate is { } rate
                ? (latencyMs is { } ms ? $"{ms:0} ms · {Rate(rate)}" : Rate(rate), FooterTone.Good)
            : status == AudioStatus.Recovering ? ("Reconnecting…", FooterTone.Caution)
            : ("Audio stopped", FooterTone.Off);
        var details = connected && note is not null ? $"{note} · {stream}" : stream;
        return new(endpoint ?? device, details, tone);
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
            HeadphoneStage.NotSetUp => new("Set up headphones", "Spare cable needed", tone),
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
