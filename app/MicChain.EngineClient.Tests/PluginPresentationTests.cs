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
    public void ChainLatencyNamesInlineNoiseSuppressionFirst()
    {
        Assert.Equal("20 ms noise suppression delay", PluginPresentation.ChainLatency(0, 960, 48000));
        Assert.Equal("20 ms noise suppression delay · 44 ms plugin latency", PluginPresentation.ChainLatency(2112, 960, 48000));
        Assert.Null(PluginPresentation.ChainLatency(0, 0, 48000));
        Assert.Null(PluginPresentation.ChainLatency(0, 960, null));
    }

    [Fact]
    public void AddedDelayCountsPluginsAndInlineNoiseSuppressionAtTheRunningRate()
    {
        var settings = System.Text.Json.JsonSerializer.Deserialize<AudioSettings>("{}")!;
        var stream = new StreamInfo("in", "In", 48000, 2, 480, 960, 10, true);
        var state = new AudioState(AudioStatus.Running, null, settings, new PassthroughInfo(stream, stream, 48000, 480),
            PluginLatencySamples: 192, EffectLatencySamples: 960);
        Assert.Equal((4.0, 20.0), PluginPresentation.AddedDelayMs(state));
        Assert.Equal((0.0, 0.0), PluginPresentation.AddedDelayMs(state with { Streams = null }));
        Assert.Equal((0.0, 0.0), PluginPresentation.AddedDelayMs(null));

        Assert.Equal("20 ms from noise suppression · 4 ms from plugins", PluginPresentation.AddedDelayText(4, 20));
        Assert.Equal("20 ms from noise suppression and 4 ms from plugins", PluginPresentation.AddedDelayText(4, 20, " and "));
        Assert.Equal("4 ms from plugins", PluginPresentation.AddedDelayText(4, 0));
        Assert.Equal("", PluginPresentation.AddedDelayText(0, 0));
    }
}
