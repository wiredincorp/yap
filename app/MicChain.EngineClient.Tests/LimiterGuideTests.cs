using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class LimiterGuideTests
{
    private static readonly EffectConfig Limiter = new() { Kind = EffectKind.Limiter };

    [Fact]
    public void A_new_limiter_is_the_safety_style_and_says_it_only_stops_clipping()
    {
        Assert.Equal("Safety", LimiterGuide.Match(Limiter with { ReleaseMs = 150 })?.Name);
        Assert.Equal("Holds every peak under -1 dB, so your voice never clips. Turn up Loudness to sound louder.",
            LimiterGuide.Describe(Limiter));
    }

    [Fact]
    public void Each_style_applies_its_settings_and_is_recognised_until_one_is_changed()
    {
        foreach (var style in LimiterGuide.Styles)
        {
            var applied = LimiterGuide.Apply(Limiter, style);
            Assert.Same(style, LimiterGuide.Match(applied));
            Assert.Null(LimiterGuide.Match(applied with { GainDb = style.DriveDb + 0.5f }));
        }
        Assert.Equal(LimiterGuide.Styles.Count, LimiterGuide.Styles.Select(s => s.Name).Distinct().Count());
    }

    [Fact]
    public void The_description_follows_loudness_and_recovery()
    {
        Assert.Equal("Raises your voice by 8 dB, then holds every peak under -1 dB, so it never clips.",
            LimiterGuide.Describe(Limiter with { GainDb = 8, ReleaseMs = 80 }));
        Assert.Equal("Lowers your voice by 3 dB and holds every peak under -6 dB. Fast recovery keeps it loud, but can make the level pump.",
            LimiterGuide.Describe(Limiter with { GainDb = -3, CeilingDb = -6, ReleaseMs = 20 }));
        Assert.EndsWith("you stay quieter for a moment after a loud word.", LimiterGuide.Describe(Limiter with { ReleaseMs = 800 }));
        Assert.StartsWith("Bypassed", LimiterGuide.Describe(Limiter with { Enabled = false }));
    }

    [Fact]
    public void The_live_readout_says_how_much_is_held_down()
    {
        Assert.Equal("Holding down 4.2 dB", LimiterGuide.Holding(-4.2f));
        Assert.Equal("Under the line", LimiterGuide.Holding(-0.05f));
        Assert.Equal("Under the line", LimiterGuide.Holding(0));
    }
}
