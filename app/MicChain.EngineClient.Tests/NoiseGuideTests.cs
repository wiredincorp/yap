using System.Text.Json;
using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class NoiseGuideTests
{
    private static readonly EffectConfig Suppressor = new() { Kind = EffectKind.NoiseSuppression };

    [Fact]
    public void A_new_suppressor_is_full_strength_and_says_what_it_removes()
    {
        Assert.Equal(-100, Suppressor.RangeDb);
        Assert.Equal("Full", NoiseGuide.Strengths.Single(s => Math.Abs(s.RangeDb - Suppressor.RangeDb) < 0.5f).Name);
        Assert.StartsWith("Removes steady noise like fans", NoiseGuide.Describe(Suppressor));
        Assert.EndsWith("It adds no delay.", NoiseGuide.Describe(Suppressor));
    }

    [Fact]
    public void The_description_follows_the_range()
    {
        Assert.StartsWith("Turns steady noise down by up to 12 dB", NoiseGuide.Describe(Suppressor with { RangeDb = -12 }));
        Assert.StartsWith("Set to remove nothing", NoiseGuide.Describe(Suppressor with { RangeDb = 0 }));
        Assert.StartsWith("Bypassed", NoiseGuide.Describe(Suppressor with { Enabled = false }));
    }

    [Fact]
    public void The_live_readout_says_how_much_is_removed()
    {
        Assert.Equal("Removing 23 dB", NoiseGuide.Removing(true, -23.2f));
        Assert.Equal("Letting your voice through", NoiseGuide.Removing(true, -0.4f));
        Assert.Equal("Bypassed", NoiseGuide.Removing(false, -23));
    }

    [Fact]
    public void It_is_offered_on_the_mic_chain_of_an_engine_that_can_run_it()
    {
        string[] capable = [NoiseGuide.Capability];
        Assert.True(NoiseGuide.Offered(EffectKind.NoiseSuppression, headphones: false, capable));
        Assert.False(NoiseGuide.Offered(EffectKind.NoiseSuppression, headphones: true, capable));
        Assert.False(NoiseGuide.Offered(EffectKind.NoiseSuppression, headphones: false, []));
        Assert.False(NoiseGuide.Offered(EffectKind.NoiseSuppression, headphones: false, null));
        Assert.True(NoiseGuide.Offered(EffectKind.Gate, headphones: true, null));
    }

    [Fact]
    public void The_ctrl_k_toggle_adds_switches_on_or_switches_off()
    {
        var gate = new EffectConfig { Kind = EffectKind.Gate };
        Assert.Equal(NoiseGuide.ToggleAction.Add, NoiseGuide.Toggle([gate]));
        Assert.Equal(NoiseGuide.ToggleAction.TurnOff, NoiseGuide.Toggle([gate, Suppressor]));
        Assert.Equal(NoiseGuide.ToggleAction.TurnOn, NoiseGuide.Toggle([Suppressor with { Enabled = false }]));
        // One left off is enough to offer On: it then switches them all on.
        Assert.Equal(NoiseGuide.ToggleAction.TurnOn, NoiseGuide.Toggle([Suppressor, Suppressor with { Enabled = false }]));
        Assert.Equal("Turn noise suppression off", NoiseGuide.ToggleText(NoiseGuide.ToggleAction.TurnOff).Title);
        Assert.Equal("Turn noise suppression on", NoiseGuide.ToggleText(NoiseGuide.ToggleAction.Add).Title);
    }

    [Fact]
    public void It_is_sent_to_the_engine_by_its_protocol_name()
    {
        var json = JsonSerializer.Serialize(Suppressor);
        Assert.Contains("\"noiseSuppression\"", json);
        Assert.Equal(EffectKind.NoiseSuppression, JsonSerializer.Deserialize<EffectConfig>(json)!.Kind);
    }
}
