namespace MicChain.App;

/// <summary>Reduces a sampled line in plot coordinates before it crosses the XAML boundary.
/// The input is sorted by increasing X. Endpoints are kept, including on horizontal segments.</summary>
internal static class PlotReduction
{
    internal readonly record struct Sample(double X, double Y);

    internal static int Reduce(Span<Sample> samples, double tolerance = 0.15)
    {
        if (samples.Length < 3) { return samples.Length; }
        var written = 1;
        var start = samples[0];
        var low = double.NegativeInfinity;
        var high = double.PositiveInfinity;
        for (var i = 1; i < samples.Length; i++)
        {
            var point = samples[i];
            var dx = point.X - start.X;
            var dy = point.Y - start.Y;
            // Each skipped sample limits the slopes of all subsequent endpoints.
            // When this endpoint no longer fits, the previous one always does.
            if (dy < low * dx || dy > high * dx)
            {
                start = samples[i - 1];
                samples[written++] = start;
                low = double.NegativeInfinity;
                high = double.PositiveInfinity;
                dx = point.X - start.X;
                dy = point.Y - start.Y;
            }
            low = Math.Max(low, (dy - tolerance) / dx);
            high = Math.Min(high, (dy + tolerance) / dx);
        }
        samples[written++] = samples[^1];
        return written;
    }
}
