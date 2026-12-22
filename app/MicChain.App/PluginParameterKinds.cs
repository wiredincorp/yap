using System.Globalization;
using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>The control yap's parameter list gives a plugin parameter.</summary>
public enum ParameterControlKind
{
    /// <summary>Read-only: its value as text.</summary>
    Text,
    /// <summary>Two states: a switch.</summary>
    Toggle,
    /// <summary>Named choices: a dropdown listing every one.</summary>
    Choice,
    /// <summary>A short list the plugin did not name (older engines): previous and next buttons.</summary>
    Stepper,
    /// <summary>Continuous, or too many steps to list: a slider.</summary>
    Slider,
}

/// <summary>How a plugin parameter is shown, searched and grouped in yap's own controls.</summary>
public static class PluginParameterKinds
{
    /// <summary>Unnamed lists with at most this many steps get a stepper instead of a slider.</summary>
    public const int MaxStepperSteps = 32;

    /// <summary>The group for parameters the plugin files under no unit.</summary>
    public const string General = "General";

    public static ParameterControlKind Kind(PluginParameter parameter) =>
        parameter.ReadOnly ? ParameterControlKind.Text
        : parameter.StepCount == 1 ? ParameterControlKind.Toggle
        : HasNamedSteps(parameter) ? ParameterControlKind.Choice
        : parameter.StepCount is > 1 and <= MaxStepperSteps ? ParameterControlKind.Stepper
        : ParameterControlKind.Slider;

    /// <summary>The engine named every step, from 0 to the step count.</summary>
    public static bool HasNamedSteps(PluginParameter parameter) =>
        parameter.StepCount > 1 && parameter.Steps is { } steps && steps.Count == parameter.StepCount + 1;

    /// <summary>The step a normalized value falls on.</summary>
    public static int StepIndex(double value, int steps) =>
        steps <= 0 ? 0 : (int)Math.Round(Math.Clamp(value, 0, 1) * steps);

    /// <summary>The normalized value of a step.</summary>
    public static double StepValue(int index, int steps) =>
        steps <= 0 ? 0 : Math.Clamp(index, 0, steps) / (double)steps;

    // Hosts only receive a normalized value and display text. Never infer a
    // linear dB or Hz scale from the plugin's formatted string.
    public static bool TryParsePercent(string input, int steps, out double value)
    {
        value = 0;
        var number = input.Trim();
        if (number.EndsWith('%')) { number = number[..^1].TrimEnd(); }
        const NumberStyles style = NumberStyles.AllowDecimalPoint | NumberStyles.AllowLeadingSign;
        if ((!double.TryParse(number, style, CultureInfo.CurrentCulture, out var percent)
            && !double.TryParse(number, style, CultureInfo.InvariantCulture, out percent))
            || !double.IsFinite(percent) || percent is < 0 or > 100) { return false; }
        value = percent / 100;
        if (steps > 0) { value = StepValue(StepIndex(value, steps), steps); }
        return true;
    }

    public static string FormatPercent(double value) =>
        $"{Math.Clamp(value, 0, 1) * 100:0.##}%";

    public static string Display(PluginParameter parameter, double value, string? text)
    {
        if (!string.IsNullOrWhiteSpace(text)) { return text; }
        if (parameter.StepCount > 0 && parameter.Steps is { } names && names.Count == parameter.StepCount + 1)
        {
            var name = names[StepIndex(value, parameter.StepCount)];
            if (!string.IsNullOrWhiteSpace(name)) { return name; }
        }
        if (parameter.StepCount == 1) { return value >= 0.5 ? "On" : "Off"; }
        return $"{value * 100:0.####}%";
    }

    /// <summary>
    /// Strips a redundant leading group prefix when the parameter is shown under
    /// that group's heading (for example "NOIS Tone" under "NOIS" becomes "Tone").
    /// </summary>
    public static string ShortTitle(PluginParameter parameter, string group)
    {
        var title = parameter.Title.Trim();
        if (string.IsNullOrWhiteSpace(group)
            || string.Equals(group, General, StringComparison.OrdinalIgnoreCase)
            || !title.StartsWith(group, StringComparison.OrdinalIgnoreCase)
            || title.Length <= group.Length)
        {
            return title;
        }
        var rest = title[group.Length..];
        if (rest[0] is not (' ' or ':' or '-' or '/' or '|')) { return title; }
        var trimmed = rest.TrimStart(' ', ':', '-', '/', '|');
        return trimmed.Length > 0 ? trimmed : title;
    }

    /// <summary>
    /// The query appears in the parameter's name, unit (group), or, for a list, one
    /// of its choices: "lookahead" finds a parameter whose options say so.
    /// </summary>
    public static bool Matches(PluginParameter parameter, string query) =>
        query.Length == 0 || query.Split(' ', StringSplitOptions.RemoveEmptyEntries).All(word =>
            parameter.Title.Contains(word, StringComparison.CurrentCultureIgnoreCase)
            || parameter.Unit.Contains(word, StringComparison.CurrentCultureIgnoreCase)
            || parameter.Units.Contains(word, StringComparison.CurrentCultureIgnoreCase)
            || (parameter.Steps?.Any(s => s.Contains(word, StringComparison.CurrentCultureIgnoreCase)) ?? false));

    /// <summary>
    /// The parameters by unit, in the order the plugin lists them; parameters
    /// without a unit form "General". When a plugin reports no units at all,
    /// repeated module prefixes (such as "NOIS Tone" or "Band 1: Freq") form
    /// groups automatically.
    /// </summary>
    public static IReadOnlyList<(string Unit, IReadOnlyList<PluginParameter> Parameters)> Groups(IEnumerable<PluginParameter> parameters)
    {
        var list = parameters as IReadOnlyList<PluginParameter> ?? parameters.ToList();
        if (list.Count == 0) { return []; }
        if (list.Any(p => !string.IsNullOrWhiteSpace(p.Unit)))
        {
            return list
                .GroupBy(p => string.IsNullOrWhiteSpace(p.Unit) ? General : p.Unit.Trim())
                .Select(g => (g.Key, (IReadOnlyList<PluginParameter>)g.ToList()))
                .ToList();
        }

        var candidates = new (string? Prefix, bool Explicit)[list.Count];
        var counts = new Dictionary<string, (string Canonical, int Count, bool Explicit)>(StringComparer.OrdinalIgnoreCase);
        for (var i = 0; i < list.Count; i++)
        {
            var (prefix, isExplicit) = SplitPrefix(list[i].Title);
            candidates[i] = (prefix, isExplicit);
            if (prefix is null) { continue; }
            counts[prefix] = counts.TryGetValue(prefix, out var existing)
                ? (existing.Canonical, existing.Count + 1, existing.Explicit || isExplicit)
                : (prefix, 1, isExplicit);
        }

        var qualifying = counts.Values.Where(v => v.Count >= 2).ToList();
        var covered = qualifying.Sum(v => v.Count);
        var hasExplicit = qualifying.Any(v => v.Explicit);
        if (qualifying.Count < 2 || covered < 4 || (!hasExplicit && list.Count < 8))
        {
            return [(General, list.ToList())];
        }

        var canonical = qualifying.ToDictionary(v => v.Canonical, v => v.Canonical, StringComparer.OrdinalIgnoreCase);
        var buckets = new Dictionary<string, List<PluginParameter>>(StringComparer.OrdinalIgnoreCase);
        var order = new List<string>();
        for (var i = 0; i < list.Count; i++)
        {
            var key = candidates[i].Prefix is { } prefix && canonical.TryGetValue(prefix, out var name) ? name : General;
            if (!buckets.TryGetValue(key, out var bucket))
            {
                bucket = [];
                buckets[key] = bucket;
                order.Add(key);
            }
            bucket.Add(list[i]);
        }
        return order.Select(name => (name, (IReadOnlyList<PluginParameter>)buckets[name])).ToList();
    }

    private static (string? Prefix, bool Explicit) SplitPrefix(string title)
    {
        var trimmed = title.Trim();
        if (trimmed.Length < 4) { return (null, false); }
        foreach (var delimiter in new[] { ": ", " - ", " / ", " | ", ":" })
        {
            var index = trimmed.IndexOf(delimiter, StringComparison.Ordinal);
            if (index is >= 2 and <= 24)
            {
                var left = trimmed[..index].Trim();
                var right = trimmed[(index + delimiter.Length)..].Trim();
                if (left.Length >= 2 && right.Length > 0 && char.IsLetter(left[0])) { return (left, true); }
            }
        }
        var space = trimmed.IndexOf(' ');
        if (space is >= 2 and <= 16)
        {
            var left = trimmed[..space];
            var right = trimmed[(space + 1)..].Trim();
            if (right.Length > 0 && char.IsLetter(left[0])) { return (left, false); }
        }
        return (null, false);
    }
}
