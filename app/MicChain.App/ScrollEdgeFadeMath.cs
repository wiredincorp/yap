namespace MicChain.App;

/// <summary>Edge fade depths in logical pixels for a scrollable viewport.</summary>
internal readonly record struct ScrollEdgeFades(float Top, float Bottom, float Left, float Right)
{
    public bool HasVertical => Top > 0f || Bottom > 0f;
    public bool HasHorizontal => Left > 0f || Right > 0f;
    public bool HasAny => HasVertical || HasHorizontal;
}

/// <summary>
/// Pure math for scroll edge fades: an edge fades only while more content sits
/// beyond it, ramps smoothly from zero as content scrolls past the edge, and
/// caps combined edge fades so the centre of small viewports stays clear.
/// </summary>
internal static class ScrollEdgeFadeMath
{
    /// <summary>Default fade depth at a clipped edge, in logical pixels.</summary>
    public const double DefaultFadeLength = 24.0;

    /// <summary>Minimum viewport span along an axis before fading activates.</summary>
    public const double MinViewportForFade = 40.0;

    /// <summary>Sub-pixel scroll tolerance so DPI rounding at rest does not show a fade.</summary>
    public const double EdgeEpsilon = 0.75;

    /// <summary>Maximum fraction of a viewport axis that start and end fades may cover together.</summary>
    public const double MaxViewportFadeFraction = 0.45;

    public static ScrollEdgeFades Compute(
        double verticalOffset,
        double scrollableHeight,
        double viewportHeight,
        bool allowVertical,
        double horizontalOffset,
        double scrollableWidth,
        double viewportWidth,
        bool allowHorizontal,
        double fadeLength = DefaultFadeLength)
    {
        var (top, bottom) = ComputeAxis(verticalOffset, scrollableHeight, viewportHeight, allowVertical, fadeLength);
        var (left, right) = ComputeAxis(horizontalOffset, scrollableWidth, viewportWidth, allowHorizontal, fadeLength);
        return new ScrollEdgeFades(top, bottom, left, right);
    }

    public static (float Start, float End) ComputeAxis(
        double offset,
        double scrollable,
        double viewport,
        bool allowed,
        double fadeLength = DefaultFadeLength)
    {
        if (!allowed || fadeLength <= 0 || !double.IsFinite(fadeLength)
            || !double.IsFinite(offset) || !double.IsFinite(scrollable) || !double.IsFinite(viewport)
            || viewport < MinViewportForFade || scrollable <= EdgeEpsilon)
        {
            return (0f, 0f);
        }

        var clamped = Math.Clamp(offset, 0, scrollable);
        var startOverflow = clamped;
        var endOverflow = scrollable - clamped;

        var start = startOverflow > EdgeEpsilon ? Math.Min(fadeLength, startOverflow) : 0.0;
        var end = endOverflow > EdgeEpsilon ? Math.Min(fadeLength, endOverflow) : 0.0;

        var total = start + end;
        var cap = viewport * MaxViewportFadeFraction;
        if (total > cap && total > 0)
        {
            var scale = cap / total;
            start *= scale;
            end *= scale;
        }

        return ((float)start, (float)end);
    }
}
