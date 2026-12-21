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

    /// <summary>
    /// The query appears in the parameter's name, unit (group), or, for a list, one
    /// of its choices: "lookahead" finds a parameter whose options say so.
    /// </summary>
    public static bool Matches(PluginParameter parameter, string query) =>
        query.Length == 0
        || parameter.Title.Contains(query, StringComparison.CurrentCultureIgnoreCase)
        || parameter.Unit.Contains(query, StringComparison.CurrentCultureIgnoreCase)
        || (parameter.Steps?.Any(s => s.Contains(query, StringComparison.CurrentCultureIgnoreCase)) ?? false);

    /// <summary>
    /// The parameters by unit, in the order the plugin lists them; parameters
    /// without a unit form "General". One group when the plugin describes none.
    /// </summary>
    public static IReadOnlyList<(string Unit, IReadOnlyList<PluginParameter> Parameters)> Groups(IEnumerable<PluginParameter> parameters) =>
        parameters
            .GroupBy(p => string.IsNullOrWhiteSpace(p.Unit) ? General : p.Unit.Trim())
            .Select(g => (g.Key, (IReadOnlyList<PluginParameter>)g.ToList()))
            .ToList();
}
