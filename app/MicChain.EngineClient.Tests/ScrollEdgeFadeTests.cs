using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class ScrollEdgeFadeTests
{
    [Fact]
    public void Fits_in_viewport_produces_no_edge_fades()
    {
        var fades = ScrollEdgeFadeMath.Compute(
            verticalOffset: 0, scrollableHeight: 0, viewportHeight: 400, allowVertical: true,
            horizontalOffset: 0, scrollableWidth: 0, viewportWidth: 600, allowHorizontal: true);
        Assert.False(fades.HasAny);
        Assert.Equal(0f, fades.Top);
        Assert.Equal(0f, fades.Bottom);
        Assert.Equal(0f, fades.Left);
        Assert.Equal(0f, fades.Right);
    }

    [Fact]
    public void Subpixel_rounding_overflow_does_not_show_ghost_fades()
    {
        var fades = ScrollEdgeFadeMath.Compute(
            verticalOffset: 0.4, scrollableHeight: 0.6, viewportHeight: 400, allowVertical: true,
            horizontalOffset: 0, scrollableWidth: 0.5, viewportWidth: 600, allowHorizontal: true);
        Assert.False(fades.HasAny);
    }

    [Fact]
    public void Only_clipped_edges_fade_and_ramps_smoothly_near_ends()
    {
        // At top: only bottom fades.
        var atTop = ScrollEdgeFadeMath.ComputeAxis(offset: 0, scrollable: 200, viewport: 400, allowed: true);
        Assert.Equal(0f, atTop.Start);
        Assert.Equal((float)ScrollEdgeFadeMath.DefaultFadeLength, atTop.End);

        // Partly scrolled from top: top ramps in proportionally, bottom stays full.
        var nearTop = ScrollEdgeFadeMath.ComputeAxis(offset: 10, scrollable: 200, viewport: 400, allowed: true);
        Assert.Equal(10f, nearTop.Start);
        Assert.Equal((float)ScrollEdgeFadeMath.DefaultFadeLength, nearTop.End);

        // Middle of content: both edges fade at full depth.
        var middle = ScrollEdgeFadeMath.ComputeAxis(offset: 100, scrollable: 200, viewport: 400, allowed: true);
        Assert.Equal((float)ScrollEdgeFadeMath.DefaultFadeLength, middle.Start);
        Assert.Equal((float)ScrollEdgeFadeMath.DefaultFadeLength, middle.End);

        // Near bottom: bottom ramps out smoothly.
        var nearBottom = ScrollEdgeFadeMath.ComputeAxis(offset: 192, scrollable: 200, viewport: 400, allowed: true);
        Assert.Equal((float)ScrollEdgeFadeMath.DefaultFadeLength, nearBottom.Start);
        Assert.Equal(8f, nearBottom.End);

        // At bottom (within epsilon): only top fades.
        var atBottom = ScrollEdgeFadeMath.ComputeAxis(offset: 199.5, scrollable: 200, viewport: 400, allowed: true);
        Assert.Equal((float)ScrollEdgeFadeMath.DefaultFadeLength, atBottom.Start);
        Assert.Equal(0f, atBottom.End);
    }

    [Fact]
    public void Disabled_axes_and_tiny_viewports_never_fade()
    {
        var disabled = ScrollEdgeFadeMath.Compute(
            verticalOffset: 50, scrollableHeight: 200, viewportHeight: 400, allowVertical: false,
            horizontalOffset: 50, scrollableWidth: 200, viewportWidth: 400, allowHorizontal: false);
        Assert.False(disabled.HasAny);

        var tiny = ScrollEdgeFadeMath.ComputeAxis(offset: 50, scrollable: 200, viewport: 32, allowed: true);
        Assert.Equal((0f, 0f), tiny);
    }

    [Fact]
    public void Short_viewports_cap_combined_fades_so_centre_stays_clear()
    {
        var (start, end) = ScrollEdgeFadeMath.ComputeAxis(offset: 100, scrollable: 200, viewport: 60, allowed: true, fadeLength: 24);
        Assert.True(start > 0f && end > 0f);
        Assert.True(start + end <= 60f * (float)ScrollEdgeFadeMath.MaxViewportFadeFraction + 0.01f);
        Assert.Equal(start, end, precision: 3);
    }

    [Fact]
    public void Horizontal_and_vertical_overflow_compute_independently()
    {
        var fades = ScrollEdgeFadeMath.Compute(
            verticalOffset: 0, scrollableHeight: 300, viewportHeight: 500, allowVertical: true,
            horizontalOffset: 100, scrollableWidth: 100, viewportWidth: 300, allowHorizontal: true);
        Assert.True(fades.HasVertical);
        Assert.True(fades.HasHorizontal);
        Assert.Equal(0f, fades.Top);
        Assert.Equal(24f, fades.Bottom);
        Assert.Equal(24f, fades.Left);
        Assert.Equal(0f, fades.Right);
    }

    [Fact]
    public void Non_finite_or_invalid_inputs_return_zero_safely()
    {
        Assert.Equal((0f, 0f), ScrollEdgeFadeMath.ComputeAxis(double.NaN, 100, 300, true));
        Assert.Equal((0f, 0f), ScrollEdgeFadeMath.ComputeAxis(10, double.PositiveInfinity, 300, true));
        Assert.Equal((0f, 0f), ScrollEdgeFadeMath.ComputeAxis(10, 100, 300, true, fadeLength: 0));
    }
}
