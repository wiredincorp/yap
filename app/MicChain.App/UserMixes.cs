using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// What the Channels page says about the user's own mixes (roadmap F7), apart from WinUI: each
/// mix's level for the mic and every channel, the devices it may play on, and its status line.
/// Until yap's own driver (M6) an output is a virtual cable, and a cable carries one mix: a
/// device that plays yap's stream, the monitor, what you hear or another mix is offered but cannot
/// be picked. yap's own mute, push to talk included, silences every mix.
/// </summary>
public static class UserMixes
{
    /// <summary>The engine capability that has the user's own mixes.</summary>
    public const string Capability = "mixes.user.v1";

    /// <summary>Mixes the user can add, besides the stream and the monitor.</summary>
    public const int MaxMixes = 4;

    /// <summary>Outputs one mix may play on.</summary>
    public const int MaxOutputs = 4;

    /// <summary>A channel's level in a mix (0 to 1); a channel the mix does not list is not in it.</summary>
    public static float Level(UserMixInfo mix, string channelId) =>
        mix.Levels.TryGetValue(channelId, out var level) && float.IsFinite(level) ? Math.Clamp(level, 0, 1) : 0;

    /// <summary>What a mix slider changes, for its tooltip.</summary>
    public static string SendTip(string mixName, ChannelKind? kind) => kind switch
    {
        null => $"How loud your voice is in {mixName}, after the mic's effects. Double-click for 100%.",
        ChannelKind.Apps => $"How much of these apps {mixName} hears, after their level. Double-click for 100%.",
        _ => $"How much of it {mixName} hears, after its level. Double-click for 100%.",
    };

    /// <summary>A playback device a mix may be put on, and why not when it may not.</summary>
    public sealed record DeviceChoice(string Id, string Name, bool Chosen, string? Taken);

    /// <summary>
    /// The playback devices <paramref name="mix"/> can play on, cables first. The device yap's stream
    /// plays on, the monitor's, the cable what you hear goes through (<paramref name="hearing"/>) and
    /// each device another mix plays on are listed as taken, with why.
    /// A chosen device that is missing stays listed, so it can be taken off.
    /// </summary>
    public static IReadOnlyList<DeviceChoice> Devices(IEnumerable<AudioDevice> devices, IReadOnlyList<UserMixInfo> mixes,
        UserMixInfo mix, string? mainOutput, string? monitor, string? hearing = null)
    {
        static bool Same(string? a, string? b) => a is not null && b is not null && string.Equals(a, b, StringComparison.OrdinalIgnoreCase);
        var chosen = mix.Outputs.Select(o => o.DeviceId).ToList();
        string? Taken(string id) =>
            chosen.Any(c => Same(c, id)) ? null
            : Same(id, mainOutput) ? "yap's stream plays here"
            : Same(id, monitor) ? "your monitor plays here"
            : Same(id, hearing) ? "what you hear plays here"
            : mixes.FirstOrDefault(m => m.Id != mix.Id && m.Outputs.Any(o => Same(o.DeviceId, id))) is { } other ? $"{other.Name} plays here"
            : null;
        var list = devices.Where(d => d.Flow == DataFlow.Render)
            .OrderBy(d => CableSetup.IsCableDevice(d.Name, out _) ? 0 : 1).ThenBy(d => d.Name, StringComparer.CurrentCultureIgnoreCase)
            .Select(d => new DeviceChoice(d.Id, d.Name, chosen.Any(c => Same(c, d.Id)), Taken(d.Id)))
            .ToList();
        foreach (var output in mix.Outputs.Where(o => list.All(d => !Same(d.Id, o.DeviceId))))
        {
            list.Add(new(output.DeviceId, AudioNotices.Unavailable(output.DeviceName), true, null));
        }
        return list;
    }

    /// <summary>The outputs a mix plays on after <paramref name="device"/> is turned on or off, at most <see cref="MaxOutputs"/>.</summary>
    public static IReadOnlyList<MixDevice> Toggle(UserMixInfo mix, DeviceChoice device, bool on)
    {
        var outputs = mix.Outputs.Where(o => !string.Equals(o.DeviceId, device.Id, StringComparison.OrdinalIgnoreCase))
            .Select(o => new MixDevice(o.DeviceId, o.DeviceName)).ToList();
        if (on && device.Taken is null && outputs.Count < MaxOutputs) { outputs.Add(new(device.Id, device.Name)); }
        return outputs;
    }

    /// <summary>
    /// An output's line: where it plays, how late and, for a cable, the recording device in
    /// <paramref name="devices"/> that other apps pick; or why it does not play.
    /// </summary>
    public static string OutputStatus(MixOutputInfo output, IEnumerable<AudioDevice> devices, bool audioRunning)
    {
        var name = output.DeviceName ?? "The output";
        if (output.Running)
        {
            var delay = output.LatencyMs is { } ms and > 0 ? $" · {ms:0} ms" : string.Empty;
            var apps = output.RecordingId is { Length: > 0 } id && devices.FirstOrDefault(d => string.Equals(d.Id, id, StringComparison.OrdinalIgnoreCase)) is { } recording
                ? $" · other apps pick {recording.Name} as their mic" : string.Empty;
            return $"{name}{delay}{apps}";
        }
        if (output.Error is { Length: > 0 } error) { return $"{name}: {error}"; }
        return audioRunning ? $"{name}: starting…" : $"{name}: starts when audio does";
    }

    /// <summary>
    /// The line under a mix's name: what is in it and where it goes. While yap itself is muted
    /// (<paramref name="yapMuted"/>) every mix is silent, and says so.
    /// </summary>
    public static string Status(UserMixInfo mix, IReadOnlyList<ChannelInfo> channels, bool audioRunning, bool yapMuted = false)
    {
        var parts = new List<string>();
        if (mix.Mic > 0) { parts.Add($"Mic {ChannelStrips.MixPercent(mix.Mic):0}%"); }
        foreach (var channel in channels)
        {
            var level = Level(mix, channel.Id);
            if (level > 0 && channel.Enabled != false) { parts.Add($"{channel.Name} {ChannelStrips.MixPercent(level):0}%"); }
        }
        var contents = parts.Count == 0 ? "Silent: raise a level above" : string.Join(", ", parts);
        var where = mix.Outputs.Count switch
        {
            0 => "no output yet: pick a cable",
            _ when !audioRunning => "starts when audio does",
            _ when mix.Outputs.All(o => o.Running) => mix.Outputs.Count == 1 ? $"plays on {mix.Outputs[0].DeviceName ?? "its output"}" : $"plays on {mix.Outputs.Count} outputs",
            _ when mix.Outputs.Any(o => o.Error is { Length: > 0 }) => "an output has a problem",
            _ => "starting…",
        };
        var text = $"{contents} · {where}";
        return mix.Muted ? $"Muted · {text}" : yapMuted ? $"Muted with yap · {text}" : text;
    }

    /// <summary>A mix name the user typed, trimmed and at most 40 characters; null when empty.</summary>
    public static string? Name(string? text) => ChannelStrips.GroupName(text);
}
