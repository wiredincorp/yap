using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>One line of the delay list: what adds delay, how much, and why, for a tooltip.</summary>
public sealed record DelayRow(string Label, string Value, string Tip, double Ms);

/// <summary>
/// The footer's delay, taken apart (roadmap L1): the input buffer, the pacing margin, each
/// effect that can add delay, the output buffer, then the output device or the virtual cable.
/// Figures that are not measured say so. Pure text, so it is tested without a window;
/// <c>MainWindow.Footer.cs</c> shows it in the output button's menu.
/// </summary>
public static class DelayList
{
    /// <summary>The submenu's title: "Delay: 23 ms", or "Delay: about 23 ms" when part of it is an estimate.</summary>
    public static string Title(DelayBreakdown delay) => $"Delay: {Total(delay)}";

    /// <summary>The total, with "about" when the path or the cable's share is an estimate.</summary>
    public static string Total(DelayBreakdown delay) =>
        (IsEstimate(delay) ? "about " : string.Empty) + Ms(delay.TotalMs);

    /// <summary>Whether any part of the total comes from buffer sizes rather than a measurement.</summary>
    public static bool IsEstimate(DelayBreakdown delay) => !delay.Measured || (delay.Cable && !delay.CableMeasured);

    /// <summary>The parts, in the order the sound passes through them. They add up to the total.</summary>
    public static IReadOnlyList<DelayRow> Rows(DelayBreakdown delay)
    {
        var estimate = delay.Measured ? string.Empty : " (estimate)";
        var rows = new List<DelayRow>
        {
            new("Input buffer" + estimate, Ms(delay.InputMs),
                "The input's packet filling up, its driver and yap waking up to take it.", delay.InputMs),
        };
        if (delay.Measured)
        {
            rows.Add(new("Safety margin", Ms(delay.MarginMs),
                "Extra time to protect against clicks and gaps. Adjust it in Audio settings.", delay.MarginMs));
        }
        foreach (var effect in delay.Effects)
        {
            rows.Add(effect.Kind == EffectKind.NoiseSuppression
                ? new(effect.Name, Ms(effect.Ms), effect.Ms > 0
                    ? "More removal adds about 20 ms. Choose No added delay for a faster response."
                    : "Works beside the sound rather than in its way, so it adds no delay.", effect.Ms)
                : new(effect.Name, Ms(effect.Ms), "The latency this plugin reports. Its own low-latency or zero-lookahead mode, if it has one, lowers it.", effect.Ms));
        }
        rows.Add(new("Output buffer" + estimate, Ms(delay.OutputBufferMs),
            "Sound waiting in yap's queue and in the output's Windows buffer.", delay.OutputBufferMs));
        // Before the path is measured there is no figure for what follows the Windows buffer:
        // NotCounted names the cable instead of showing it at 0 ms.
        if (delay.Measured && delay.Cable)
        {
            rows.Add(new(delay.CableMeasured ? "Virtual cable (measured)" : "Virtual cable (estimate)", Ms(delay.OutputMs),
                delay.CableMeasured
                    ? "Measured by recording the cable's other side, as other apps hear it."
                    : "Counted as one of the cable's periods. Choose Measure for Virtual cable delay in Audio settings to measure it.", delay.OutputMs));
        }
        else if (delay.Measured)
        {
            rows.Add(new("Output device", Ms(delay.OutputMs),
                "The output's Windows mixer, driver and hardware, after the buffer. yap can't shorten it in shared mode.", delay.OutputMs));
        }
        return rows;
    }

    /// <summary>What the total leaves out, ready to show under the rows; empty when nothing is.</summary>
    public static string NotCounted(DelayBreakdown delay)
    {
        var left = new List<string>();
        if (delay.Converted) { left.Add("Windows' rate conversion"); }
        if (delay.Cable && !delay.Measured) { left.Add("the virtual cable"); }
        if (delay.Cable) { left.Add("the receiving app's buffer"); }
        return left.Count == 0 ? string.Empty : "Not counted: " + string.Join(", ", left);
    }

    /// <summary>"0.4 ms", "3.2 ms", "23 ms".</summary>
    public static string Ms(double ms) =>
        ms < 0.05 ? "0 ms" : ms < 10 ? $"{ms:0.0} ms" : $"{ms:0} ms";
}
