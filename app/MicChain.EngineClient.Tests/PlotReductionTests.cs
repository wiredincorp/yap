using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public class PlotReductionTests
{
    [Fact]
    public void SilentSpectrumRetainsOnlyEndpoints()
    {
        var points = Enumerable.Range(0, 129).Select(i => new PlotReduction.Sample(i, 100)).ToArray();
        Assert.Equal(2, PlotReduction.Reduce(points));
        Assert.Equal(new PlotReduction.Sample(0, 100), points[0]);
        Assert.Equal(new PlotReduction.Sample(128, 100), points[1]);
    }

    [Theory]
    [InlineData(0)]
    [InlineData(0.05)]
    [InlineData(4)]
    [InlineData(90)]
    public void ResponseAndNarrowPeaksStayWithinTolerance(double noise)
    {
        var random = new Random(147);
        var original = Enumerable.Range(0, 241).Select(i =>
            new PlotReduction.Sample(i * 1.5 + random.NextDouble(), Math.Sin(i * 0.1) * 50
                + (i == 131 ? 100 : 0) + noise * random.NextDouble())).ToArray();
        var points = original.ToArray();
        int count = PlotReduction.Reduce(points);
        Assert.Equal(original[0], points[0]);
        Assert.Equal(original[^1], points[count - 1]);
        int next = 1;
        foreach (var p in original)
        {
            while (p.X > points[next].X) { next++; }
            var a = points[next - 1];
            var b = points[next];
            var value = a.Y + (b.Y - a.Y) * ((p.X - a.X) / (b.X - a.X));
            Assert.InRange(Math.Abs(value - p.Y), 0, 0.15000001);
        }
    }
}
