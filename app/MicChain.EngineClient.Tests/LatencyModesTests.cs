using System.Globalization;
using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public class LatencyModesTests
{
    private static PluginParameter Param(uint id, string title, int steps, double value, string text,
        bool readOnly = false, bool hidden = false, bool bypass = false) =>
        new(id, title, "", steps, 0, value, text, readOnly, hidden, bypass, true);

    [Fact]
    public void RowDelayMarksOnlyEffectsOverAboutTwoMilliseconds()
    {
        var culture = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        try
        {
            Assert.Null(PluginPresentation.RowDelay(0));
            Assert.Null(PluginPresentation.RowDelay(1.3));
            Assert.Null(PluginPresentation.RowDelay(2));
            Assert.Equal("+2.5 ms", PluginPresentation.RowDelay(2.5));
            Assert.Equal("+12 ms", PluginPresentation.RowDelay(12.4));
            Assert.Equal("+44 ms", PluginPresentation.RowDelay(2112 * 1000.0 / 48000));
            Assert.Equal("Adds 5.3 ms of delay to your mic", PluginPresentation.RowDelayDescription(5.333));
        }
        finally { CultureInfo.CurrentCulture = culture; }
    }

    [Fact]
    public void EffectDelayCountsOnlyAudioThatPassesThroughALoadedPlugin()
    {
        var loaded = new PluginStatus("p", true, null, 480);
        Assert.Equal(10, PluginPresentation.EffectDelayMs(loaded, 48000, enabled: true, chainBypassed: false), 6);
        Assert.Equal(5, PluginPresentation.EffectDelayMs(loaded, 96000, enabled: true, chainBypassed: false), 6);
        Assert.Equal(0, PluginPresentation.EffectDelayMs(loaded, 48000, enabled: false, chainBypassed: false));
        Assert.Equal(0, PluginPresentation.EffectDelayMs(loaded, 48000, enabled: true, chainBypassed: true));
        Assert.Equal(0, PluginPresentation.EffectDelayMs(loaded with { Quarantined = true }, 48000, true, false));
        Assert.Equal(0, PluginPresentation.EffectDelayMs(loaded with { Loaded = false }, 48000, true, false));
        Assert.Equal(0, PluginPresentation.EffectDelayMs(loaded, null, true, false));
        Assert.Equal(0, PluginPresentation.EffectDelayMs(null, 48000, true, false));
    }

    [Fact]
    public void ALowLatencySwitchThatIsOffIsSuggestedWithOneClick()
    {
        var hint = LatencyModes.Find([Param(1, "Gain", 0, 0.5, "0 dB"), Param(7, "Zero-Latency", 1, 0, "Off")]);
        Assert.NotNull(hint);
        Assert.Equal(7u, hint.Parameter.Id);
        Assert.Equal(1, hint.Target);
        Assert.Equal("Turn on", hint.Action);
        Assert.Contains("Zero-Latency", hint.Advice);
        Assert.Contains("quality", hint.Advice); // says what it trades

        Assert.Null(LatencyModes.Find([Param(7, "Zero Latency", 1, 1, "On")]));
        Assert.NotNull(LatencyModes.Find([Param(7, "low_latency mode", 1, 0, "Off")]));
    }

    [Fact]
    public void ALookaheadIsSuggestedDownToZero()
    {
        var hint = LatencyModes.Find([Param(3, "Lookahead", 0, 0.4, "5.0 ms")]);
        Assert.NotNull(hint);
        Assert.Equal(0, hint.Target);
        Assert.Equal("Set to 0", hint.Action);

        var toggle = LatencyModes.Find([Param(3, "Look-ahead", 1, 1, "On")]);
        Assert.Equal("Turn off", toggle?.Action);

        Assert.Null(LatencyModes.Find([Param(3, "Lookahead", 0, 0, "0 ms")]));
        Assert.Null(LatencyModes.Find([Param(3, "Lookahead", 0, 0.2, "0.00 ms")]));
        Assert.Null(LatencyModes.Find([Param(3, "Lookahead", 1, 1, "Off")]));
    }

    [Fact]
    public void AZeroLookaheadSwitchWinsOverTheLookaheadAmount()
    {
        var hint = LatencyModes.Find([Param(3, "Lookahead", 0, 0.4, "5.0 ms"), Param(4, "Zero Lookahead", 1, 0, "Off")]);
        Assert.Equal(4u, hint?.Parameter.Id);
        // Once it is on, the switch itself is not mistaken for a lookahead to turn off.
        Assert.Null(LatencyModes.Find([Param(4, "Zero Lookahead", 1, 1, "On")]));
    }

    [Fact]
    public void LinearPhaseModesAreNamedWithoutGuessingWhichStepIsLowest()
    {
        var toggle = LatencyModes.Find([Param(2, "Linear Phase", 1, 1, "On")]);
        Assert.Equal(0, toggle?.Target);
        Assert.Equal("Turn off", toggle?.Action);
        Assert.Null(LatencyModes.Find([Param(2, "Linear Phase", 1, 0, "Off")]));

        var list = LatencyModes.Find([Param(5, "Phase Mode", 2, 0.5, "Linear")]);
        Assert.NotNull(list);
        Assert.Null(list.Target);
        Assert.Null(list.Action);
        Assert.Contains("Phase Mode", list.Advice);
        Assert.Null(LatencyModes.Find([Param(5, "Phase Mode", 2, 0, "Zero Latency")]));
        Assert.Null(LatencyModes.Find([Param(5, "Phase Mode", 2, 1, "Natural")]));

        Assert.NotNull(LatencyModes.Find([Param(6, "Latency", 2, 1, "High")]));
        Assert.Null(LatencyModes.Find([Param(6, "Latency", 2, 0, "Low")]));
        Assert.Null(LatencyModes.Find([Param(6, "Latency", 2, 0, "Minimum phase")]));
    }

    [Fact]
    public void ParametersTheUserCannotChangeAreIgnored()
    {
        Assert.Null(LatencyModes.Find([Param(1, "Low Latency", 1, 0, "Off", readOnly: true)]));
        Assert.Null(LatencyModes.Find([Param(1, "Low Latency", 1, 0, "Off", hidden: true)]));
        Assert.Null(LatencyModes.Find([Param(1, "Lookahead", 0, 0.5, "5 ms", bypass: true)]));
        Assert.Null(LatencyModes.Find([Param(1, "Reported latency", 0, 0.5, "512", readOnly: true)]));
        Assert.Null(LatencyModes.Find([Param(1, "Threshold", 0, 0.5, "-12 dB"), Param(2, "Release", 0, 0.5, "50 ms")]));
        Assert.Null(LatencyModes.Find([]));
    }
}
