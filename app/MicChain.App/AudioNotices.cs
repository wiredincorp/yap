using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>One entry in the ASIO driver picker; <see cref="AudioNotices.AutomaticAsio"/> is the input's own driver.</summary>
public sealed record AsioChoice(string Value, string Label);

/// <summary>What the audio notice on the mixer says, worked out from the engine's state.</summary>
public static class AudioNotices
{
    /// <summary>
    /// The notice to show, most serious first: an error, then a saved input the engine
    /// replaced with the Windows default, then a monitor problem. <c>null</c> when all is well.
    /// </summary>
    public static (string Message, bool IsError)? Problem(AudioState state)
    {
        if (state.Error is { } error)
        {
            return (CableSetup.StuckDevice(error) is { } stuck ? $"{stuck.Name} keeps stopping. {CableSetup.StuckAdvice}." : error, true);
        }
        if (state.DeviceFallbacks is { Count: > 0 } fallbacks)
        {
            var message = string.Join(" ", fallbacks.Select(f => f.Message));
            var input = fallbacks.Any(f => f.Role == "capture") ? state.Streams?.Capture.DeviceName : null;
            return (input is null ? message : $"{message} Now using {input}.", false);
        }
        return state.MonitorError is { } monitor ? (monitor, false) : null;
    }

    /// <summary>How the streams were opened, where that differs from what was asked: ASIO and exclusive mode.</summary>
    public static string StreamNotes(PassthroughInfo streams)
    {
        var notes = new List<string>();
        var capture = streams.Capture;
        if (capture.AsioDriver is { } driver)
        {
            // Generic drivers that wrap Windows can add a lot; say what the driver itself reports.
            notes.Add(capture.StreamLatencyMs >= 0.5
                ? $"Input runs on {driver}, which reports {capture.StreamLatencyMs:0} ms of input delay."
                : $"Input runs on {driver}.");
        }
        else if (capture.AsioFallback is { } reason)
        {
            notes.Add(capture.AsioTried is { } tried ? $"{tried} not used: {reason}." : $"ASIO not used: {reason}.");
        }
        if (streams.Capture.ExclusiveFallback is { } input) { notes.Add($"Input not exclusive: {input}."); }
        if (streams.Render.ExclusiveFallback is { } output) { notes.Add($"Output not exclusive: {output}."); }
        return string.Join(" ", notes);
    }

    /// <summary>Single-line technical summary of active ASIO / exclusive stream fallbacks.</summary>
    public static string CompactStreamStatus(PassthroughInfo streams)
    {
        var parts = new List<string>();
        var capture = streams.Capture;
        if (capture.AsioDriver is { } driver)
        {
            parts.Add(capture.StreamLatencyMs >= 0.5
                ? $"ASIO active · {driver} ({capture.StreamLatencyMs:0} ms)"
                : $"ASIO active · {driver}");
        }
        else if (capture.AsioFallback is { } reason)
        {
            var shortReason = reason.StartsWith("its buffer", StringComparison.OrdinalIgnoreCase)
                ? reason.Replace("its buffer of ", "").Replace(" is no shorter than Windows' ", " ≥ Windows ")
                : reason;
            parts.Add(capture.AsioTried is { } tried ? $"{tried} skipped · {shortReason}" : $"ASIO skipped · {shortReason}");
        }
        if (streams.Capture.ExclusiveFallback is { } input) { parts.Add($"Input shared ({input})"); }
        if (streams.Render.ExclusiveFallback is { } output) { parts.Add($"Output shared ({output})"); }
        return string.Join(" · ", parts);
    }

    /// <summary>The value the ASIO driver picker uses for "the input's own driver".</summary>
    public const string AutomaticAsio = "";

    /// <summary>
    /// The ASIO driver picker: the input's own driver first, then every installed driver, and a
    /// saved driver that is no longer installed so the choice stays visible.
    /// </summary>
    public static IReadOnlyList<AsioChoice> AsioChoices(IEnumerable<string> installed, string? saved)
    {
        var choices = new List<AsioChoice> { new(AutomaticAsio, "The input's own driver, if it has one") };
        choices.AddRange(installed.Order(StringComparer.OrdinalIgnoreCase).Select(name => new AsioChoice(name, name)));
        if (!string.IsNullOrWhiteSpace(saved) && !choices.Any(c => string.Equals(c.Value, saved, StringComparison.OrdinalIgnoreCase)))
        {
            choices.Add(new(saved, $"{saved} (not installed)"));
        }
        return choices;
    }

    /// <summary>The driver whose control panel can be opened: the one in use, the one tried, or the one chosen.</summary>
    public static string? AsioPanelDriver(PassthroughInfo? streams, AudioSettings settings) =>
        streams?.Capture.AsioDriver ?? streams?.Capture.AsioTried ?? NullIfEmpty(settings.AsioDriver);

    /// <summary>An ASIO driver was declined, so trying again after changing its buffer makes sense.</summary>
    public static bool CanRetryAsio(PassthroughInfo? streams) =>
        streams?.Capture is { AsioDriver: null, AsioTried: not null };

    private static string? NullIfEmpty(string? value) => string.IsNullOrWhiteSpace(value) ? null : value;

    /// <summary>
    /// The line under the gain lock switch: what it holds and how often it has put the level
    /// back, or why it is not holding. Empty while the lock is off.
    /// </summary>
    /// <param name="inputName">The name of the input it holds, when the device list has it.</param>
    public static string GainLockStatus(AudioSettings settings, GainLockState? lockState, string? inputName)
    {
        if (!settings.GainLock) { return string.Empty; }
        if (lockState?.Error is { } error) { return $"Cannot hold the level: {error}."; }
        if (lockState?.DeviceId is null) { return "Holds the level while yap's microphone is on."; }
        if (lockState.Level is not { } level) { return "Reading the input's level…"; }
        var on = string.IsNullOrWhiteSpace(inputName) ? string.Empty : $" on {inputName}";
        var holding = $"Holding {Percent(level)}{on}.";
        return lockState.Restores switch
        {
            0 => holding,
            1 => $"{holding} Put back once, from {Percent(lockState.LastRestoredFrom)}.",
            var count => $"{holding} Put back {count} times, last from {Percent(lockState.LastRestoredFrom)}.",
        };
    }

    private static string Percent(float? level) =>
        level is { } value ? $"{Math.Round(value * 100, MidpointRounding.AwayFromZero):0}%" : "another level";

    /// <summary>How a saved device that is not in the device list is named in the picker.</summary>
    public static string Unavailable(string? savedName) =>
        string.IsNullOrWhiteSpace(savedName) ? "Selected device (unavailable)" : $"{savedName} (not connected)";
}
