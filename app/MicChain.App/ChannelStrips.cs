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

    /// <summary>A group's apps for its status line: up to three names, then how many more.</summary>
    public static string MemberText(IReadOnlyList<string> names) => names.Count switch
    {
        0 => "No apps yet: pick this group for an app on App audio",
        <= 3 => string.Join(", ", names),
        _ => $"{string.Join(", ", names.Take(2))} and {names.Count - 2} more",
    };

    /// <summary>The line under a channel's name.</summary>
    public static string Status(ChannelInfo channel, IReadOnlyList<AppAudioInfo> apps, bool audioRunning)
    {
        var where = channel.Monitored ? "your mic and your monitor" : "your mic only, not your monitor";
        var text = channel.Kind switch
        {
            ChannelKind.Soundboard => $"Sounds you play go to {where}",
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

    /// <summary>The Mic strip's line: its effects, or that it is muted.</summary>
    public static string MicStatus(AudioState? state) =>
        state is null ? "Engine disconnected"
            : state.Settings.Muted ? "Muted · unmute from the footer"
            : $"Effects on your voice · {Effects(state.Settings.Chain ?? new(false, []))}";

    /// <summary>The What you hear strip's line: on or off, and its effects.</summary>
    public static string HearStatus(AudioState? state) =>
        state?.Settings.Headphones is not { } settings ? "Needs a newer engine"
            : !settings.Enabled ? "Off: set it up to put effects on everything you hear"
            : $"On · {Effects(settings.Chain ?? new(false, []))}";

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

    /// <summary>A group name the user typed, trimmed and at most 40 characters; null when empty.</summary>
    public static string? GroupName(string? text)
    {
        var name = text?.Trim() ?? string.Empty;
        return name.Length == 0 ? null : name.Length > 40 ? name[..40] : name;
    }
}
