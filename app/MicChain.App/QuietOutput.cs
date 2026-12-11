using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>A playback device that can be the quiet output.</summary>
public sealed record QuietChoice(string Id, string Name);

/// <summary>
/// Taking apps off the speakers (roadmap F8), apart from WinUI: which outputs can be the quiet
/// output, what the setting says, and each app's status line. The engine moves the apps; it
/// refuses outputs that are heard or that carry the mic, and this list leaves them out.
/// </summary>
public static class QuietOutput
{
    /// <summary>The engine capability that can take apps off the speakers.</summary>
    public const string Capability = "apps.output.v1";

    /// <summary>What the setting trades, shown beside its switch.</summary>
    public const string Explanation =
        "Apps you send into your mic still play on your speakers. Turn this on to take the apps you mark off them: " +
        "while one is in your mic, yap sends it to an output you don't listen to, so it reaches your listeners through " +
        "its channel only. yap puts it back when it stops. This uses a Windows setting that isn't documented: " +
        "a Windows update can break it, and yap then tells you.";

    /// <summary>Where to put an app back by hand, if yap no longer can.</summary>
    public const string ResetHint = "To put apps back yourself: Settings › System › Sound › Volume mixer › Reset.";

    private static readonly string[] VirtualHints = ["cable", "virtual", "voicemeeter", "vb-audio", "blackhole", "loopback"];

    /// <summary>
    /// The playback devices that can be the quiet output: not Windows' default outputs, not where
    /// yap's mic plays (the cable), the monitor, the What you hear path, or an output of one of the
    /// user's mixes. Virtual cables come first, as the likeliest outputs nobody listens to. A chosen
    /// device that is gone stays listed.
    /// </summary>
    public static IReadOnlyList<QuietChoice> Choices(IReadOnlyList<AudioDevice> devices, AudioState? state, AppOutputState? output,
        IReadOnlyList<UserMixInfo>? mixes = null)
    {
        var settings = state?.Settings;
        var heard = new[]
        {
            settings?.RenderDeviceId, state?.Streams?.Render.DeviceId, settings?.MonitorDeviceId,
            settings?.Headphones is { Enabled: true } phones ? phones.SourceDeviceId : null,
            settings?.Headphones is { Enabled: true } phones2 ? phones2.OutputDeviceId : null,
        }.Concat((mixes ?? []).SelectMany(m => m.Outputs).Select(o => o.DeviceId))
            .Where(id => !string.IsNullOrEmpty(id)).ToHashSet(StringComparer.OrdinalIgnoreCase);
        var choices = devices
            .Where(d => d.Flow == DataFlow.Render && !d.IsDefault && !d.IsDefaultCommunications && !heard.Contains(d.Id))
            .OrderBy(d => LooksVirtual(d.Name) ? 0 : 1).ThenBy(d => d.Name, StringComparer.CurrentCultureIgnoreCase)
            .Select(d => new QuietChoice(d.Id, d.Name)).ToList();
        if (output?.DeviceId is { Length: > 0 } saved && choices.All(c => !string.Equals(c.Id, saved, StringComparison.OrdinalIgnoreCase)))
        {
            var present = devices.FirstOrDefault(d => string.Equals(d.Id, saved, StringComparison.OrdinalIgnoreCase));
            choices.Add(new(saved, present is null ? AudioNotices.Unavailable(output.DeviceName) : $"{present.Name} (heard)"));
        }
        return choices;
    }

    private static bool LooksVirtual(string name) =>
        VirtualHints.Any(hint => name.Contains(hint, StringComparison.OrdinalIgnoreCase));

    /// <summary>The line under the setting: what is wrong, or what it does now.</summary>
    public static string Summary(AppOutputState output)
    {
        if (!output.Available)
        {
            return $"Windows no longer lets yap change an app's output ({output.Error ?? "unknown reason"}). {ResetHint}";
        }
        if (!output.Enabled)
        {
            return output.Moved.Count > 0 ? "Putting apps back on your speakers…" : string.Empty;
        }
        if (output.Problem is { Length: > 0 } problem) { return problem; }
        return output.Moved.Count switch
        {
            0 => "Mark an app below with its speaker button. It leaves your speakers while it's in your mic.",
            1 => "1 app is off your speakers.",
            var n => $"{n} apps are off your speakers.",
        };
    }

    /// <summary>Whether an app's speaker button shows: the setting is on and the app goes into the mic.</summary>
    public static bool ShowsButton(AppAudioInfo app, AppOutputState? output) =>
        output is { Enabled: true } && app.Enabled;

    /// <summary>An app row's status line.</summary>
    public static string Status(AppAudioInfo app, AppOutputState? output) => app switch
    {
        { Error: { Length: > 0 } error } => error,
        { Enabled: true, Capturing: true, SpeakersOff: true } => "In your mic · off your speakers",
        { Enabled: true, Capturing: true, OffSpeakers: true, OutputError: { Length: > 0 } error } when output is { Enabled: true } =>
            $"In your mic · still on your speakers: {error}",
        { Enabled: true, Capturing: true } => "In your mic",
        { Enabled: true, Running: false } => "Not running · joins your mic when it starts",
        { Enabled: true } => "Waiting for audio to start",
        { Active: true } => "Playing",
        { Running: true } => "Quiet",
        _ => "Not running",
    };
}
