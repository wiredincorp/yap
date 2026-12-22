namespace MicChain.App;

/// <summary>
/// Pure pointer math for effect-list dragging. Hit testing uses the snapshot of
/// original slots captured at drag start, never the moving preview or shifted rows.
/// </summary>
internal static class ChainDragPolicy
{
    public const double Slop = 6;
    public const int HoldMs = 260;
    private const double TargetHysteresis = 4;
    private const double RemoveHysteresis = 12;

    public static int Target(IReadOnlyList<double> centers, int current, double center)
    {
        if (centers.Count <= 1) { return 0; }
        current = Math.Clamp(current, 0, centers.Count - 1);
        // Cross the midpoint plus a small dead band so jittery pointer motion
        // never flips adjacent rows back and forth.
        while (current + 1 < centers.Count && center > (centers[current] + centers[current + 1]) / 2 + TargetHysteresis) { current++; }
        while (current > 0 && center < (centers[current - 1] + centers[current]) / 2 - TargetHysteresis) { current--; }
        return current;
    }

    public static double RemoveThreshold(double width) => Math.Clamp(width * 0.28, 64, 112);

    public static double RemoveProgress(double dx, double width) =>
        Math.Clamp(Math.Abs(dx) / RemoveThreshold(width), 0, 1);

    /// <summary>
    /// True once a press-held row has slid far enough sideways to arm removal.
    /// Quick drags without an initial hold never remove effects.
    /// </summary>
    public static bool Remove(bool held, bool armed, double dx, double dy, double width)
    {
        if (!held) { return false; }
        var distance = Math.Abs(dx);
        var hysteresis = armed ? RemoveHysteresis : 0;
        var threshold = RemoveThreshold(width) - hysteresis;
        if (distance < threshold) { return false; }
        var farSideways = Math.Clamp(width * 0.42, 110, 160) - hysteresis;
        return distance >= farSideways || distance > Math.Abs(dy) * 1.15;
    }

    /// <summary>Vertical translation for a sibling row while <paramref name="from"/> hovers at <paramref name="to"/>.</summary>
    public static double SiblingOffset(int index, int from, int to, double draggedSpan)
    {
        if (index == from || from == to) { return 0; }
        if (from < to && index > from && index <= to) { return -draggedSpan; }
        if (to < from && index >= to && index < from) { return draggedSpan; }
        return 0;
    }

    /// <summary>Top coordinate of the open target slot for <paramref name="from"/> at <paramref name="to"/>.</summary>
    public static double TargetSlotTop(IReadOnlyList<double> tops, IReadOnlyList<double> heights, int from, int to)
    {
        if (tops.Count == 0) { return 0; }
        from = Math.Clamp(from, 0, tops.Count - 1);
        to = Math.Clamp(to, 0, tops.Count - 1);
        if (to <= from) { return tops[to]; }
        return tops[to] + heights[to] - heights[from];
    }
}
