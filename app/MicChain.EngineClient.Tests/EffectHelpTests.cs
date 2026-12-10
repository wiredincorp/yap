using MicChain.App;
using MicChain.EngineClient;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class EffectHelpTests
{
    [Theory]
    [InlineData(EffectKind.Gain)]
    [InlineData(EffectKind.HighPass)]
    [InlineData(EffectKind.Equalizer)]
    [InlineData(EffectKind.Gate)]
    [InlineData(EffectKind.Compressor)]
    [InlineData(EffectKind.Limiter)]
    [InlineData(EffectKind.NoiseSuppression)]
    public void Every_built_in_effect_explains_its_graph_knobs_and_the_app_shortcuts(EffectKind kind)
    {
        Assert.NotEmpty(EffectHelp.Purpose(kind));
        var sections = EffectHelp.For(kind);
        Assert.Equal(3, sections.Count);
        Assert.Equal("Knobs", sections[1].Title);
        Assert.Equal("Anywhere in yap", sections[2].Title);
        Assert.All(sections, section => Assert.All(section.Tips, tip => { Assert.NotEmpty(tip.Gesture); Assert.NotEmpty(tip.Does); }));
    }

    [Fact]
    public void A_plugin_gets_plugin_tips_instead_of_knobs()
    {
        var sections = EffectHelp.For(EffectKind.Plugin);
        Assert.Equal(["Plugin", "Anywhere in yap"], sections.Select(s => s.Title));
        Assert.Contains(EffectHelp.Shortcuts, tip => tip.Gesture == "Ctrl + ,");
    }

    [Fact]
    public void The_compressor_and_gate_say_what_their_settings_do()
    {
        var compressor = new EffectConfig { Kind = EffectKind.Compressor, ThresholdDb = -24, Ratio = 4, GainDb = 4, Mix = 50 };
        Assert.Equal("Above -24 dB your voice is turned down 4:1, then raised 4 dB. Mix keeps 50% of your untouched voice. Drag across the graph to move the threshold.",
            EffectHelp.DescribeCompressor(compressor));
        Assert.StartsWith("At 1:1 nothing is turned down yet.", EffectHelp.DescribeCompressor(compressor with { Ratio = 1 }));
        var gate = new EffectConfig { Kind = EffectKind.Gate, ThresholdDb = -45, RangeDb = -100 };
        Assert.Contains("the room is silenced.", EffectHelp.DescribeGate(gate));
        Assert.Contains("turned down 20 dB.", EffectHelp.DescribeGate(gate with { RangeDb = -20 }));
    }
}
