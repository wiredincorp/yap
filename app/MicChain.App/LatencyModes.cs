using System.Globalization;
using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// A plugin's own setting that cuts its delay, as the plugin pane suggests it.
/// <paramref name="Target"/> is the normalized value that applies it, when one
/// click can (a switch, or a lookahead to zero); otherwise the user picks the
/// option in the plugin, and <paramref name="Action"/> is null.
/// </summary>
internal sealed record LatencyModeHint(PluginParameter Parameter, string Advice, double? Target, string? Action);

/// <summary>
/// Finds a plugin's low-latency or zero-lookahead mode from its parameter
/// names. Plugins don't declare such a mode, so this reads titles and current
/// values; when nothing matches it says nothing rather than guess.
/// </summary>
internal static class LatencyModes
{
    /// <summary>Names of a switch that turns a low-latency mode on.</summary>
    private static readonly string[] LowLatencyNames =
        ["low latency", "lowest latency", "zero latency", "no latency", "min latency", "minimum latency", "zero lookahead", "no lookahead"];

    private static readonly string[] LookaheadNames = ["lookahead", "look ahead"];

    /// <summary>Choice texts that already are the low-delay option.</summary>
    private static readonly string[] LowChoiceWords = ["low", "zero", "min", "off", "none", "live", "real time", "realtime"];

    /// <summary>
    /// The suggestion for these parameters at their current values, or null when
    /// the plugin has no mode yap can recognise, or it is already in use.
    /// </summary>
    internal static LatencyModeHint? Find(IEnumerable<PluginParameter> parameters)
    {
        var usable = parameters.Where(p => !p.ReadOnly && !p.Hidden && !p.Bypass).Select(p => (Parameter: p, Name: Normalize(p.Title))).ToList();

        // 1. A switch made for it: "Low latency", "Zero latency", "Zero lookahead".
        foreach (var (p, name) in usable.Where(u => LowLatencyNames.Any(u.Name.Contains)))
        {
            if (p.StepCount == 1)
            {
                if (p.Value < 0.5) { return new(p, $"Turn on “{p.Title}” to cut this plugin's delay. It may cost a little quality.", 1, "Turn on"); }
            }
            else if (IsOff(p.Text))
            {
                return new(p, $"Turn on “{p.Title}” in the plugin to cut its delay. It may cost a little quality.", null, null);
            }
        }

        // 2. A lookahead amount: limiters and de-essers delay the audio by it.
        foreach (var (p, name) in usable.Where(u => LookaheadNames.Any(u.Name.Contains) && !LowLatencyNames.Any(u.Name.Contains)))
        {
            if (p.Value <= 1e-4 || IsOff(p.Text)) { continue; }
            return p.StepCount == 1
                ? new(p, $"Turn off “{p.Title}” to cut this plugin's delay. Fast peaks may get through less cleanly.", 0, "Turn off")
                : new(p, $"Set “{p.Title}” to 0 to cut this plugin's delay. Fast peaks may get through less cleanly.", 0, "Set to 0");
        }

        // 3. Linear phase: an EQ that keeps phase intact by delaying the audio.
        foreach (var (p, name) in usable.Where(u => u.Name.Contains("linear phase", StringComparison.Ordinal)))
        {
            if (p.StepCount == 1 && p.Value >= 0.5)
            {
                return new(p, $"Turn off “{p.Title}” to cut this plugin's delay. Phase shifts a little near the bands you change.", 0, "Turn off");
            }
        }

        // 4. A mode list: "Latency", "Phase mode", "Processing mode" set to a linear or high-latency option.
        foreach (var (p, name) in usable.Where(u => u.Parameter.StepCount > 1 && IsModeList(u.Name) && !LowLatencyNames.Any(u.Name.Contains)))
        {
            var text = Normalize(p.Text);
            if (text.Contains("linear", StringComparison.Ordinal) || (name.Contains("latency", StringComparison.Ordinal) && !LowChoiceWords.Any(text.Contains)))
            {
                return new(p, $"Choose the zero-latency or minimum-phase option in “{p.Title}” to cut this plugin's delay. It may cost a little quality.", null, null);
            }
        }
        return null;
    }

    private static bool IsModeList(string name) =>
        name.Contains("latency", StringComparison.Ordinal) ||
        (name.Contains("phase", StringComparison.Ordinal) && (name.Contains("mode", StringComparison.Ordinal) || name.Contains("type", StringComparison.Ordinal))) ||
        name.Contains("processing mode", StringComparison.Ordinal);

    /// <summary>Whether a value's text reads as off or zero ("Off", "0 ms", "0.00").</summary>
    private static bool IsOff(string text)
    {
        var value = Normalize(text);
        if (value is "off" or "no" or "false" or "disabled" or "none") { return true; }
        var number = new string(value.TakeWhile(c => char.IsDigit(c) || c is '.' or '-' or '+').ToArray());
        return number.Length > 0 && double.TryParse(number, NumberStyles.Float, CultureInfo.InvariantCulture, out var parsed) && parsed == 0;
    }

    /// <summary>Lower case, with '-', '_' and runs of spaces read as one space.</summary>
    internal static string Normalize(string text)
    {
        var chars = text.Trim().ToLowerInvariant().Select(c => c is '-' or '_' ? ' ' : c).ToArray();
        return string.Join(' ', new string(chars).Split(' ', StringSplitOptions.RemoveEmptyEntries));
    }
}
