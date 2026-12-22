using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// What the Channels page says about each channel, apart from WinUI: its level as a percentage,
/// its meter, its effects in a few words, the apps in a group, and a status line. The second
/// input's buffer choices say what each trades.
/// </summary>
public static class ChannelStrips
{
    /// <summary>The engine capability that has channels.</summary>
    public const string Capability = "channels.v1";

    /// <summary>The level slider's top, in percent (+6 dB).</summary>
    public const double MaxPercent = 200;

    /// <summary>A level (linear) as the slider's percentage.</summary>
    public static double Percent(float level) => Math.Round(Math.Clamp(level, 0, MaxPercent / 100) * 100);

    /// <summary>The slider's percentage as a level (linear).</summary>
    public static double Level(double percent) => Math.Clamp(double.IsFinite(percent) ? percent : 100, 0, MaxPercent) / 100;

    /// <summary>A peak (linear) as a share of the meter, -48 dB to 0 dB.</summary>
    public static double MeterFraction(float peak)
    {
        var db = 20 * Math.Log10(Math.Max(peak, 1e-5f));
        return Math.Clamp((db + 48) / 48, 0, 1);
    }

    /// <summary>A built-in effect's short name.</summary>
    public static string EffectName(EffectKind kind) => kind switch
    {
        EffectKind.HighPass => "High-pass",
        EffectKind.Equalizer => "EQ",
        EffectKind.NoiseSuppression => "Noise suppression",
        _ => kind.ToString(),
    };

    /// <summary>The chain in a few words: none, one or two names, or how many.</summary>
    public static string Effects(ChainConfig chain)
    {
        var on = chain.Effects.Where(e => e.Enabled).ToList();
        if (on.Count == 0) { return "No effects"; }
        if (chain.Bypassed) { return on.Count == 1 ? "1 effect, bypassed" : $"{on.Count} effects, bypassed"; }
        return on.Count <= 2 ? string.Join(", ", on.Select(e => EffectName(e.Kind))) : $"{on.Count} effects";
    }

    /// <summary>How many effects run: for the Effects button.</summary>
    public static int ActiveEffects(ChainConfig chain) => chain.Bypassed ? 0 : chain.Effects.Count(e => e.Enabled);

    /// <summary>The routed apps in a group, by name; the default group also has apps without one.</summary>
    public static IReadOnlyList<string> Members(ChannelInfo group, IReadOnlyList<AppAudioInfo> apps, string defaultGroup = "apps") =>
        apps.Where(a => a.Enabled && (a.Group ?? defaultGroup) == group.Id).Select(a => a.Name).ToList();

    /// <summary>Keep empty custom groups and configured defaults available for editing.</summary>
    public static bool ShowGroup(ChannelInfo group, IReadOnlyList<AppAudioInfo> apps, bool advanced) =>
        advanced || group.Id != "apps" || group.Muted || group.Level != 1 || group.Chain.Effects.Count > 0
        || group.Stream is not (null or 1) || group.Monitor is not (null or 0)
        || apps.Any(app => app.Enabled && (app.Group ?? "apps") == group.Id);

    /// <summary>A group's apps for its status line: up to three names, then how many more.</summary>
    public static string MemberText(IReadOnlyList<string> names) => names.Count switch
    {
        0 => "No apps yet. Select an app in Share apps to get started.",
        <= 3 => string.Join(", ", names),
        _ => $"{string.Join(", ", names.Take(2))} and {names.Count - 2} more",
    };

    /// <summary>The engine capability that has two mixes: the stream and the monitor.</summary>
    public const string MixCapability = "mixes.v1";

    /// <summary>The ID that sets the mic's levels in the mixes.</summary>
    public const string MicId = "mic";

    /// <summary>A mix level (linear, 0 to 1) as its slider's percentage.</summary>
    public static double MixPercent(float level) => Math.Round(Math.Clamp(float.IsFinite(level) ? level : 0, 0, 1) * 100);

    /// <summary>A mix slider's percentage as a level (linear, 0 to 1).</summary>
    public static double MixLevel(double percent) => Math.Clamp(double.IsFinite(percent) ? percent : 100, 0, 100) / 100;

    /// <summary>A channel's level in the stream and in the monitor; from an engine without mixes, its fixed routing.</summary>
    public static (float Stream, float Monitor) Mix(ChannelInfo channel) =>
        (channel.Stream ?? 1, channel.Monitor ?? (channel.Monitored ? 1 : 0));

    /// <summary>Where a sound goes, from its level in each mix: for status lines.</summary>
    public static string Where(float stream, float monitor) => (stream > 0, monitor > 0) switch
    {
        (true, true) => "your mic and your monitor",
        (true, false) => "your mic only, not your monitor",
        (false, true) => "your monitor only, not your mic",
        _ => "neither your mic nor your monitor",
    };

    /// <summary>
    /// What a mix slider changes, for its tooltip: <paramref name="kind"/> is null for the mic.
    /// An app group's monitor level warns that the apps would play twice.
    /// </summary>
    public static string MixTip(ChannelKind? kind, bool monitor) => (kind, monitor) switch
    {
        (null, false) => "How loud your voice is in the stream: the mic other apps hear. Double-click for 100%.",
        (null, true) => "How loud your own voice is in your headphones. At 0% you hear only the channels. Double-click for 100%.",
        (ChannelKind.Apps, true) => "How much of these apps you hear through yap. Unless they are off your speakers, you already hear them from the apps themselves, so above 0% they play twice, a little later.",
        (_, false) => "How much of it the stream hears: the mic other apps use. After its level. Double-click for 100%.",
        _ => "How much of it you hear in your monitor. After its level. Double-click for 100%.",
    };

    /// <summary>The line under a channel's name.</summary>
    public static string Status(ChannelInfo channel, IReadOnlyList<AppAudioInfo> apps, bool audioRunning)
    {
        var (stream, monitor) = Mix(channel);
        var where = Where(stream, monitor);
        var text = channel.Kind switch
        {
            ChannelKind.Soundboard => $"Sounds you play go to {where}",
            ChannelKind.Apps when channel.Id != "apps" && !apps.Any(app => app.Enabled && app.Group == channel.Id)
                => "No apps yet. Choose this group beside a shared app.",
            ChannelKind.Apps => MemberText(Members(channel, apps)),
            _ => channel switch
            {
                { Enabled: not true } => "Off: mix in a second microphone or an instrument",
                { DeviceId: null or "" } => "Choose the input to mix in",
                { Error: { Length: > 0 } error } => error,
                { Running: true } => $"{channel.DeviceName ?? "The input"} goes to {where}",
                _ when !audioRunning => "Starts when audio does",
                _ => "Starting…",
            },
        };
        return channel.Muted ? $"Muted · {text}" : text;
    }

    /// <summary>The Mic strip's line: its effects, or that it is muted; and where it goes when that is unusual.</summary>
    public static string MicStatus(AudioState? state, MicMix? mix = null)
    {
        if (state is null) { return "Engine disconnected"; }
        if (state.Settings.Muted) { return "Muted · unmute from the footer"; }
        var effects = $"Effects on your voice · {Effects(state.Settings.Chain ?? new(false, []))}";
        return mix is { } m && (m.Stream <= 0 || m.Monitor <= 0) ? $"Goes to {Where(m.Stream, m.Monitor)} · {effects}" : effects;
    }

    /// <summary>A second input's buffer: its label and what it trades.</summary>
    public sealed record BufferChoice(InputBuffer Buffer, string Label, string Tip);

    /// <summary>The second input's buffers, quickest first; Steady is the safe default.</summary>
    public static readonly IReadOnlyList<BufferChoice> Buffers =
    (BufferChoice[])[
        new(InputBuffer.Quick, "Quick · 15 ms", "Heard soonest. May crackle on a busy computer, or when the two devices' clocks drift apart."),
        new(InputBuffer.Balanced, "Balanced · 25 ms", "A little later, and fewer crackles than Quick."),
        new(InputBuffer.Steady, "Steady · 40 ms (default)", "Rides out drift and busy moments, like app audio. The safe choice."),
    ];

    /// <summary>The channel's glyph, as on the mixer pages.</summary>
    public static string Glyph(ChannelKind kind) => kind switch
    {
        ChannelKind.Soundboard => "",
        ChannelKind.Apps => "",
        _ => "",
    };

    // ---- The console ------------------------------------------------------------------

    /// <summary>A strip's widest and narrowest width, in effective pixels.</summary>
    public const double StripWidth = 132, MinStripWidth = 104;

    /// <summary>Below this window width the inspector moves under the console.</summary>
    public const double DockedInspectorWidth = 820;

    /// <summary>The inspector's width while it sits beside the console.</summary>
    public const double InspectorWidth = 300;

    /// <summary>
    /// How wide each of <paramref name="count"/> strips is in a console <paramref name="available"/>
    /// pixels wide: full width when they fit, narrower down to <see cref="MinStripWidth"/>, and
    /// from there the console scrolls sideways.
    /// </summary>
    public static double StripWidthFor(double available, int count, double spacing = 6)
    {
        if (count <= 0 || !double.IsFinite(available)) { return StripWidth; }
        var fit = Math.Floor((available - spacing * (count - 1)) / count);
        return Math.Clamp(fit, MinStripWidth, StripWidth);
    }

    /// <summary>The square tag on a strip: MIC, IN2, SFX, APP or MIX.</summary>
    public static string Tag(ChannelKind? kind) => kind switch
    {
        null => "MIC",
        ChannelKind.Input => "IN2",
        ChannelKind.Soundboard => "SFX",
        ChannelKind.Apps => "APP",
        _ => "CH",
    };

    /// <summary>The one line under a strip's name: its device, its sounds or its apps.</summary>
    public static string Sub(ChannelInfo channel, IReadOnlyList<AppAudioInfo> apps, int sounds)
    {
        if (channel.Muted) { return "Muted"; }
        return channel.Kind switch
        {
            ChannelKind.Soundboard => sounds switch { 0 => "No sounds yet", 1 => "1 sound", _ => $"{sounds} sounds" },
            ChannelKind.Apps => Members(channel, apps) is { Count: > 0 } names
                ? (names.Count <= 2 ? string.Join(", ", names) : $"{names[0]} +{names.Count - 1}")
                : "No apps yet",
            _ => channel switch
            {
                { Enabled: not true } => "Off",
                { DeviceId: null or "" } => "Choose an input",
                { Error: { Length: > 0 } } => "Problem: see Routing",
                _ => channel.DeviceName ?? "Input",
            },
        };
    }

    /// <summary>
    /// Call and chat apps already hear you: sharing one into your mic sends your listeners back
    /// to themselves. Matched on the executable's name.
    /// </summary>
    public static bool IsCallApp(string exe)
    {
        var name = Path.GetFileNameWithoutExtension(exe ?? string.Empty).ToLowerInvariant();
        return name is "discord" or "discordptb" or "discordcanary" or "teams" or "ms-teams" or "msteams" or "zoom" or "skype"
            or "slack" or "whatsapp" or "telegram" or "signal" or "webex" or "ciscocollabhost" or "guilded" or "teamspeak" or "ts3client_win64"
            or "mumble" or "element" or "facetime";
    }

    /// <summary>The warning beside a call app.</summary>
    public const string CallAppWarning = "Call app · Echo risk";

    /// <summary>yap's own processes never show as Windows mixer strips or shareable apps.</summary>
    public static bool IsOwnProcess(string? exeOrPath)
    {
        if (string.IsNullOrWhiteSpace(exeOrPath)) { return false; }
        var file = Path.GetFileName(exeOrPath.Trim());
        return string.Equals(file, "yap.exe", StringComparison.OrdinalIgnoreCase)
            || string.Equals(file, "yap-engine.exe", StringComparison.OrdinalIgnoreCase)
            || string.Equals(file, "micchain-engine.exe", StringComparison.OrdinalIgnoreCase);
    }

    /// <summary>
    /// Stable strip key for a Windows playback session: groups multiple streams from the
    /// same app on the same playback device into one strip, like Windows Volume Mixer.
    /// </summary>
    public static string SessionKey(string deviceId, string? exeOrPath, bool isSystemSounds, string instanceId)
    {
        var dev = (deviceId ?? string.Empty).Trim().ToLowerInvariant();
        if (isSystemSounds) { return $"windows:sys:{dev}"; }
        var file = string.IsNullOrWhiteSpace(exeOrPath) ? null : Path.GetFileName(exeOrPath.Trim());
        return !string.IsNullOrEmpty(file)
            ? $"windows:app:{dev}:{file.ToLowerInvariant()}"
            : $"windows:inst:{instanceId}";
    }

    /// <summary>
    /// Every playback endpoint has a System sounds session; show the default output's
    /// session plus any other endpoint whose system sounds are actively playing.
    /// </summary>
    public static bool IncludeSystemSounds(string deviceId, string? defaultDeviceId, bool active) =>
        active || (!string.IsNullOrEmpty(defaultDeviceId) && string.Equals(deviceId, defaultDeviceId, StringComparison.OrdinalIgnoreCase));

    /// <summary>Friendly name for a Windows playback session, preferring version metadata over bare exe names.</summary>
    public static string SessionDisplayName(bool isSystemSounds, string? fileDescription, string? productName, string? path, string? sessionDisplayName, uint pid)
    {
        if (isSystemSounds) { return "System sounds"; }
        static string? Clean(string? value)
        {
            var trimmed = value?.Trim();
            return string.IsNullOrEmpty(trimmed) || trimmed.StartsWith('@') ? null : trimmed;
        }
        return Clean(fileDescription)
            ?? Clean(productName)
            ?? Clean(string.IsNullOrWhiteSpace(path) ? null : Path.GetFileNameWithoutExtension(path))
            ?? Clean(sessionDisplayName)
            ?? (pid > 0 ? $"App {pid}" : "Audio session");
    }

    /// <summary>Only an enabled route with a matching executable owns a Windows session.</summary>
    public static AppAudioInfo? SessionApp(string? exe, IReadOnlyList<AppAudioInfo> apps) =>
        string.IsNullOrEmpty(exe) ? null : apps.FirstOrDefault(app => string.Equals(app.Exe, exe, StringComparison.OrdinalIgnoreCase));

    public static string? AssignedGroup(AppAudioInfo? app) => app is { Enabled: true } ? app.Group ?? "apps" : null;

    /// <summary>Executable path for an app group's strip icon, preferring running apps without flickering on activity.</summary>
    public static string? GroupIcon(string group, IReadOnlyList<AppAudioInfo> apps) =>
        apps.Where(app => AssignedGroup(app) == group && !string.IsNullOrEmpty(app.Path))
            .OrderByDescending(app => app.Running)
            .Select(app => app.Path)
            .FirstOrDefault();

    /// <summary>Apps that can join <paramref name="group"/>, playing and running ones first.</summary>
    public static IReadOnlyList<AppAudioInfo> PickerCandidates(IReadOnlyList<AppAudioInfo> apps, string group) =>
        apps.Where(app => AssignedGroup(app) != group && !IsOwnProcess(app.Exe))
            .OrderByDescending(app => app.Active)
            .ThenByDescending(app => app.Running)
            .ThenBy(app => app.Name, StringComparer.CurrentCultureIgnoreCase)
            .ToList();

    /// <summary>Subtitle and warning flag for one row in the Add an app picker.</summary>
    public static (string Text, bool IsWarning) PickerSubtitle(AppAudioInfo app, IReadOnlyList<ChannelInfo> groups, AppOutputState? output)
    {
        var where = app.Enabled
            ? $"In {groups.FirstOrDefault(g => g.Id == (app.Group ?? "apps"))?.Name ?? "another group"}"
            : QuietOutput.Status(app, output);
        if (!IsCallApp(app.Exe)) { return (where, false); }
        return app.Enabled ? ($"{where} · {CallAppWarning}", true) : (CallAppWarning, true);
    }

    /// <summary>One-line subtitle for an unassigned Windows playback strip.</summary>
    public static string WindowsSessionSub(bool muted, bool active, string? deviceName) =>
        muted ? "Muted" : !string.IsNullOrWhiteSpace(deviceName) ? deviceName : active ? "Playing" : "Quiet";

    /// <summary>Detailed status line for an unassigned Windows playback strip.</summary>
    public static string WindowsSessionStatus(bool muted, bool active, string? deviceName)
    {
        var state = muted ? "Muted" : active ? "Playing" : "Quiet";
        return string.IsNullOrWhiteSpace(deviceName) ? state : $"{state} · {deviceName}";
    }

    /// <summary>A level as the console's readout: a whole percent, or "−∞" when off.</summary>
    public static string Readout(double percent) => percent <= 0 ? "OFF" : $"{Math.Round(percent):0}";

    /// <summary>A peak (linear) as the master readout in dBFS, one decimal, or "−∞".</summary>
    public static string PeakText(float peak) =>
        peak <= 1e-5f || !float.IsFinite(peak) ? "−∞" : (20 * Math.Log10(peak)).ToString("0.0", System.Globalization.CultureInfo.InvariantCulture).Replace("-", "−");

    /// <summary>A group name the user typed, trimmed and at most 40 characters; null when empty.</summary>
    public static string? GroupName(string? text)
    {
        var name = text?.Trim() ?? string.Empty;
        return name.Length == 0 ? null : name.Length > 40 ? name[..40] : name;
    }
}
