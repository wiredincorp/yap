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
}
