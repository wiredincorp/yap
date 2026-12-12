using System.Text.Json;
using MicChain.App;
using MicChain.EngineClient;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class DelayListTests
{
    private static DelayBreakdown Measured(bool cable = false, bool cableMeasured = false, bool converted = false, params EffectDelay[] effects) =>
        new(TotalMs: 12 + effects.Sum(e => e.Ms), SampleRate: 48000, PathMs: 12, Measured: true, InputMs: 3.2f, MarginMs: 1,
            OutputBufferMs: 6.5f, OutputMs: 1.3f, Cable: cable, CableMeasured: cableMeasured,
            EffectsMs: effects.Sum(e => e.Ms), Effects: effects, Converted: converted);

    private static readonly EffectDelay Limiter = new(EffectKind.Plugin, "Lookahead Limiter", 10, "limiter");
    private static readonly EffectDelay Noise = new(EffectKind.NoiseSuppression, "Noise suppression", 0);

    [Fact]
    public void A_measured_device_output_lists_each_part_in_the_order_the_sound_takes()
    {
        var delay = Measured(effects: [Noise, Limiter]);

        var rows = DelayList.Rows(delay);

        Assert.Equal(
            [("Input buffer", "3.2 ms"), ("Safety margin", "1.0 ms"), ("Noise suppression", "0 ms"),
             ("Lookahead Limiter", "10 ms"), ("Output buffer", "6.5 ms"), ("Output device", "1.3 ms")],
            rows.Select(r => (r.Label, r.Value)));
        Assert.All(rows, row => Assert.False(string.IsNullOrWhiteSpace(row.Tip)));
        Assert.Equal("Delay: 22 ms", DelayList.Title(delay));
        Assert.False(DelayList.IsEstimate(delay));
        Assert.Equal(string.Empty, DelayList.NotCounted(delay));
    }

    [Fact]
    public void Inline_noise_suppression_shows_its_delay_and_says_why()
    {
        var delay = Measured(effects: [Noise with { Ms = 20 }]);

        var row = DelayList.Rows(delay).Single(r => r.Label == "Noise suppression");

        Assert.Equal("20 ms", row.Value);
        Assert.Equal(20, row.Ms);
        Assert.Contains("More removal", row.Tip);
        Assert.Equal("Delay: 32 ms", DelayList.Title(delay));
        Assert.Contains("no delay", DelayList.Rows(Measured(effects: [Noise])).Single(r => r.Label == "Noise suppression").Tip);
    }

    [Fact]
    public void An_estimated_cable_is_labelled_as_an_estimate_and_the_total_says_about()
    {
        var delay = Measured(cable: true);

        var cable = DelayList.Rows(delay)[^1];

        Assert.Equal(("Virtual cable (estimate)", "1.3 ms"), (cable.Label, cable.Value));
        Assert.Contains("Measure", cable.Tip);
        Assert.True(DelayList.IsEstimate(delay));
        Assert.Equal("Delay: about 12 ms", DelayList.Title(delay));
        Assert.Equal("Not counted: the receiving app's buffer", DelayList.NotCounted(delay));
        Assert.DoesNotContain(DelayList.Rows(delay), row => row.Label == "Output device");
    }

    [Fact]
    public void A_measured_cable_is_labelled_measured()
    {
        var delay = Measured(cable: true, cableMeasured: true, converted: true);

        Assert.Equal("Virtual cable (measured)", DelayList.Rows(delay)[^1].Label);
        Assert.Equal("Delay: 12 ms", DelayList.Title(delay));
        Assert.Equal("Not counted: Windows' rate conversion, the receiving app's buffer", DelayList.NotCounted(delay));
    }

    [Fact]
    public void Before_the_delay_is_measured_the_buffers_are_estimates_and_no_margin_is_shown()
    {
        var delay = Measured(converted: true) with { Measured = false, InputMs = 10, MarginMs = 0, OutputBufferMs = 15, OutputMs = 0, PathMs = 25, TotalMs = 25 };

        var rows = DelayList.Rows(delay);

        Assert.Equal([("Input buffer (estimate)", "10 ms"), ("Output buffer (estimate)", "15 ms")], rows.Select(r => (r.Label, r.Value)));
        Assert.Equal("Delay: about 25 ms", DelayList.Title(delay));
        Assert.Equal("Not counted: Windows' rate conversion", DelayList.NotCounted(delay));
    }

    [Fact]
    public void Before_the_delay_is_measured_a_cable_is_named_as_not_counted_rather_than_shown_at_zero()
    {
        var delay = Measured(cable: true) with { Measured = false, InputMs = 10, MarginMs = 0, OutputBufferMs = 15, OutputMs = 0, PathMs = 25, TotalMs = 25 };

        Assert.DoesNotContain(DelayList.Rows(delay), row => row.Label.StartsWith("Virtual cable", StringComparison.Ordinal));
        Assert.Equal("Not counted: the virtual cable, the receiving app's buffer", DelayList.NotCounted(delay));
        Assert.Equal("Delay: about 25 ms", DelayList.Title(delay));
    }

    [Fact]
    public void Small_delays_keep_a_decimal_and_large_ones_round()
    {
        Assert.Equal("0 ms", DelayList.Ms(0.01));
        Assert.Equal("0.4 ms", DelayList.Ms(0.42));
        Assert.Equal("9.9 ms", DelayList.Ms(9.94));
        Assert.Equal("42 ms", DelayList.Ms(41.6));
    }

    [Fact]
    public void The_engine_answer_reads_into_the_breakdown()
    {
        var delay = JsonSerializer.Deserialize("""
            {"totalMs":22.5,"sampleRate":48000,"pathMs":12.5,"measured":true,"inputMs":3,"marginMs":1,
             "outputBufferMs":7.5,"outputMs":1,"cable":true,"cableMeasured":false,"effectsMs":10,
             "effects":[{"kind":"noiseSuppression","name":"Noise suppression","ms":0},
                        {"kind":"plugin","id":"p1","name":"Limiter","ms":10}],
             "converted":false,"futureField":1}
            """, EngineJsonContext.Default.DelayBreakdown)!;

        Assert.Equal(22.5f, delay.TotalMs);
        Assert.True(delay.Cable);
        Assert.Equal([EffectKind.NoiseSuppression, EffectKind.Plugin], delay.Effects.Select(e => e.Kind));
        Assert.Equal("p1", delay.Effects[1].Id);
        Assert.Null(delay.Effects[0].Id);
    }
}
