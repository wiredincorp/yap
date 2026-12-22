using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class EffectAmountTests
{
    [Theory]
    [InlineData(100, -1, false, 95)]
    [InlineData(100, 1, false, 100)]
    [InlineData(0, -1, false, 0)]
    [InlineData(37, 1, false, 40)]
    [InlineData(37, -1, false, 35)]
    [InlineData(40, 1, false, 45)]
    [InlineData(37, 1, true, 38)]
    [InlineData(37.5f, -1, true, 37)]
    public void Steps_land_on_the_grid_and_stay_in_range(float mix, int direction, bool fine, float expected) =>
        Assert.Equal(expected, EffectAmount.Next(mix, direction, fine));

    [Fact]
    public void Drag_supports_coarse_fine_and_clamps_to_range()
    {
        Assert.Equal(60, EffectAmount.Drag(50, 15, fine: false), 3);
        Assert.Equal(52.5, EffectAmount.Drag(50, 15, fine: true), 3);
        Assert.Equal(100, EffectAmount.Drag(95, 30, fine: false), 3);
        Assert.Equal(0, EffectAmount.Drag(5, -30, fine: false), 3);

        // Mid-drag switch to fine mode preserves sub-step travel.
        var mid = EffectAmount.Drag(50, 1, fine: true);
        Assert.True(mid > 50 && mid < 51);
        Assert.Equal(51, EffectAmount.Drag(mid, 5, fine: true), 3);
    }

    [Fact]
    public void Summaries_name_the_amount_except_where_the_compressor_names_its_mix()
    {
        var gain = new EffectConfig { Kind = EffectKind.Gain, Mix = 65 };
        Assert.Equal("+3 dB · 65%", EffectAmount.WithAmount("+3 dB", gain));
        Assert.Equal("+3 dB", EffectAmount.WithAmount("+3 dB", gain with { Mix = 100 }));
        Assert.Equal("4:1", EffectAmount.WithAmount("4:1", gain with { Kind = EffectKind.Compressor }));
        Assert.Equal("Amount 65%", EffectAmount.Label(gain));
        Assert.Equal("Amount 0% · untouched", EffectAmount.Label(gain with { Mix = 0 }));
    }

    [Fact]
    public void Previews_blend_the_untouched_input_back_in()
    {
        // Gain: half of a doubled signal plus half of the input is 1.5x.
        var gain = new EffectConfig { Kind = EffectKind.Gain, GainDb = 6.0206f, Mix = 50 };
        Assert.Equal(20 * Math.Log10(1.5), EffectResponse.FrequencyDb(gain, 1000, 48000), 3);
        var curve = new double[3];
        EffectResponse.EvaluateFrequencyCurve(gain, [0.01, 0.1, 0.4], 48000, curve);
        Assert.All(curve, db => Assert.Equal(20 * Math.Log10(1.5), db, 3));

        // An EQ at no amount is flat; a bell at its centre has no phase shift,
        // so half of +12 dB there is the level sum of the two.
        var bell = new EffectConfig { Kind = EffectKind.Equalizer, FrequencyHz = 1000, Q = 1, GainDb = 12, Mix = 0 };
        Assert.Equal(0, EffectResponse.FrequencyDb(bell, 300, 48000), 6);
        var half = bell with { Mix = 50 };
        Assert.Equal(20 * Math.Log10(0.5 + 0.5 * Math.Pow(10, 12 / 20.0)), EffectResponse.FrequencyDb(half, 1000, 48000), 2);
        // Phase matters: a high-pass blended half and half at its cutoff is not
        // the magnitude average, and far below it only the dry half remains.
        var highPass = new EffectConfig { Kind = EffectKind.HighPass, FrequencyHz = 1000, Q = 0.707f, Mix = 50 };
        Assert.Equal(20 * Math.Log10(0.5), EffectResponse.FrequencyDb(highPass, 20, 48000), 1);
        Assert.Equal(0, EffectResponse.FrequencyDb(highPass, 15000, 48000), 1);

        // Steady state: a closed gate at half amount lets half the level through.
        var gate = new EffectConfig { Kind = EffectKind.Gate, ThresholdDb = -40, RangeDb = -100, Mix = 50 };
        Assert.Equal(-60 + 20 * Math.Log10(0.5), EffectResponse.SteadyOutputDb(gate, -60), 3);
        // The compressor's own mix is applied once, not twice.
        var compressor = new EffectConfig { Kind = EffectKind.Compressor, ThresholdDb = -20, Ratio = 4, Mix = 50 };
        var expected = 20 * Math.Log10(0.5 + 0.5 * Math.Pow(10, -15 / 20.0));
        Assert.Equal(expected, EffectResponse.SteadyOutputDb(compressor, 0), 3);
    }
}
