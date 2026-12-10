using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public class PluginPresentationTests
{
    [Fact]
    public void RetryRequiresBothQuarantineAndEngineSupport()
    {
        var crashed = new PluginStatus("crashed", false, "Access violation", 0, true);
        Assert.True(PluginPresentation.CanRetry(crashed, true));
        Assert.False(PluginPresentation.CanRetry(crashed, false));
        Assert.False(PluginPresentation.CanRetry(crashed with { Quarantined = false }, true));
        Assert.False(PluginPresentation.CanRetry(null, true));
    }

    [Fact]
    public void ChainLatencyUsesTheActiveSampleRate()
    {
        Assert.Equal("44 ms plugin latency", PluginPresentation.ChainLatency(2112, 48000));
        Assert.Equal("22 ms plugin latency", PluginPresentation.ChainLatency(2112, 96000));
        Assert.Null(PluginPresentation.ChainLatency(0, 48000));
        Assert.Null(PluginPresentation.ChainLatency(2112, null));
        Assert.Null(PluginPresentation.ChainLatency(2112, 0));
    }

    [Fact]
    public void RowsShowDelayOnlyAboveAbout2Ms()
    {
        Assert.Null(PluginPresentation.RowDelay(0, 48000));
        Assert.Null(PluginPresentation.RowDelay(64, 48000)); // 1.3 ms
        Assert.Null(PluginPresentation.RowDelay(96, 48000)); // exactly 2 ms
        Assert.Equal("+2.5 ms", PluginPresentation.RowDelay(120, 48000));
        Assert.Equal("+10 ms", PluginPresentation.RowDelay(480, 48000));
        Assert.Equal("+44 ms", PluginPresentation.RowDelay(2112, 48000));
        // The same plugin at 96 kHz reports the same samples: half the time.
        Assert.Equal("+22 ms", PluginPresentation.RowDelay(2112, 96000));
        Assert.Null(PluginPresentation.RowDelay(2112, null));
        Assert.Null(PluginPresentation.RowDelay(2112, 0));
    }

    [Fact]
    public void RowDelayTipSaysAnEffectThatIsOffAddsNothingYet()
    {
        Assert.Equal("Adds 10 ms of delay (480 samples, reported by the plugin)", PluginPresentation.RowDelayTip(480, 48000, true));
        Assert.Equal("Adds 10 ms of delay when it is on (480 samples, reported by the plugin)", PluginPresentation.RowDelayTip(480, 48000, false));
    }

    private static PluginParameter Parameter(string title, double value, int steps = 0, bool readOnly = false, bool hidden = false) =>
        new(1, title, "", steps, 0, value, "", readOnly, hidden, false, true);

    [Fact]
    public void FindsTheLowLatencySwitchFirst()
    {
        var hint = PluginPresentation.LowLatencyHint([Parameter("Lookahead", 0.5), Parameter("Zero-Latency", 0, steps: 1), Parameter("Output", 0.5)]);
        Assert.NotNull(hint);
        Assert.Equal("Zero-Latency", hint.Parameter.Title);
        Assert.Equal("Turn it on.", hint.Advice);
    }

    [Theory]
    [InlineData("Look-ahead", 0.3, 0, "Set it to 0, or as low as it goes.")]
    [InlineData("LOOKAHEAD", 1, 1, "Turn it off.")]
    [InlineData("Linear Phase", 1, 1, "Turn it off.")]
    [InlineData("Phase Mode", 0.5, 2, "Choose minimum or zero-latency phase.")]
    [InlineData("Minimum phase", 0, 1, "Turn it on.")]
    [InlineData("Latency", 0.5, 3, "Choose its lowest setting.")]
    [InlineData("Low_Latency mode", 0.5, 2, "Choose its low-latency setting.")]
    [InlineData("Oversampling", 0.25, 4, "Turn it down, or off.")]
    public void SuggestsWhatToSet(string title, double value, int steps, string advice)
    {
        var hint = PluginPresentation.LowLatencyHint([Parameter(title, value, steps)]);
        Assert.NotNull(hint);
        Assert.Equal(advice, hint.Advice);
        Assert.False(string.IsNullOrWhiteSpace(hint.Trade));
    }

    [Theory]
    [InlineData("Zero Latency", 1, 1)]   // already on
    [InlineData("Lookahead", 0, 0)]      // already none
    [InlineData("Linear phase", 0, 1)]   // already off
    [InlineData("Minimum phase", 1, 1)]  // already on
    [InlineData("Oversampling", 0, 4)]   // already off
    [InlineData("Phase invert", 1, 1)]   // not about delay
    [InlineData("Attack", 0.4, 0)]
    [InlineData("Output gain", 0.5, 0)]
    public void SaysNothingWhenTheSettingIsAlreadyFastOrUnrelated(string title, double value, int steps) =>
        Assert.Null(PluginPresentation.LowLatencyHint([Parameter(title, value, steps)]));

    [Fact]
    public void SkipsParametersTheUserCannotSet()
    {
        Assert.Null(PluginPresentation.LowLatencyHint([Parameter("Lookahead", 0.5, readOnly: true)]));
        Assert.Null(PluginPresentation.LowLatencyHint([Parameter("Lookahead", 0.5, hidden: true)]));
        Assert.Null(PluginPresentation.LowLatencyHint([]));
    }
}
