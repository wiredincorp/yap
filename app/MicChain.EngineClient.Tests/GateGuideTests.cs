using System.Text.Json;
using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class GateGuideTests
{
    private static readonly EffectConfig Gate = new() { Kind = EffectKind.Gate, ThresholdDb = -40 };
    private static readonly EffectConfig Suppressor = new() { Kind = EffectKind.NoiseSuppression };

    [Fact]
    public void A_gate_opens_for_any_sound_until_asked_and_older_chains_read_the_same()
    {
        Assert.False(Gate.VoiceAware);
        Assert.Equal("Any sound", GateGuide.Modes.Single(mode => mode.VoiceAware == Gate.VoiceAware).Name);

        // Off is left out of what goes to the engine, so an engine without the option takes it.
        var chain = new ChainConfig(false, [Gate]);
        var plain = JsonSerializer.Serialize(chain, EngineJsonContext.Default.ChainConfig);
        Assert.DoesNotContain("voiceAware", plain);
        var aware = JsonSerializer.Serialize(chain with { Effects = [Gate with { VoiceAware = true }] }, EngineJsonContext.Default.ChainConfig);
        Assert.Contains("\"voiceAware\":true", aware);
        Assert.True(JsonSerializer.Deserialize(aware, EngineJsonContext.Default.ChainConfig)!.Effects[0].VoiceAware);

        // A saved chain from before the option.
        var old = JsonSerializer.Deserialize("""{"bypassed":false,"effects":[{"kind":"gate","thresholdDb":-40}]}""", EngineJsonContext.Default.ChainConfig)!;
        Assert.False(old.Effects[0].VoiceAware);
        Assert.DoesNotContain("voiceAware", JsonSerializer.Serialize(old, EngineJsonContext.Default.ChainConfig));
    }

    [Fact]
    public void Turning_it_on_is_an_edit()
    {
        Assert.NotEqual(Gate, Gate with { VoiceAware = true });
        Assert.Equal(Gate with { VoiceAware = true }, Gate with { VoiceAware = true });
    }

    [Fact]
    public void It_is_offered_on_voice_chains_of_an_engine_that_runs_it()
    {
        string[] capable = [GateGuide.Capability];
        Assert.True(GateGuide.Offered(voiceChain: true, capable, Gate));
        Assert.False(GateGuide.Offered(voiceChain: false, capable, Gate));
        Assert.False(GateGuide.Offered(voiceChain: true, ["chain.v1"], Gate));
        Assert.False(GateGuide.Offered(voiceChain: true, null, Gate));
        // Once on, it shows anywhere, so it can be turned off.
        Assert.True(GateGuide.Offered(voiceChain: false, null, Gate with { VoiceAware = true }));
    }

    [Fact]
    public void The_voice_check_comes_from_the_nearest_suppression_that_is_on_before_the_gate()
    {
        EffectConfig[] chain = [Gate, Suppressor, Gate, Suppressor with { Enabled = false }];
        Assert.Equal(GateGuide.VoiceCheck.Own, GateGuide.CheckFor(chain, 0));
        Assert.Equal(GateGuide.VoiceCheck.Suppressor, GateGuide.CheckFor(chain, 2));
        EffectConfig[] switchedOff = [Suppressor with { Enabled = false }, Gate];
        Assert.Equal(GateGuide.VoiceCheck.Own, GateGuide.CheckFor(switchedOff, 1));
    }

    [Fact]
    public void The_description_says_where_the_check_comes_from_and_what_it_trades()
    {
        Assert.Equal("", GateGuide.Describe(Gate, GateGuide.VoiceCheck.Own));
        var aware = Gate with { VoiceAware = true };
        var shared = GateGuide.Describe(aware, GateGuide.VoiceCheck.Suppressor);
        Assert.Contains("Uses noise suppression’s speech detection", shared);
        Assert.DoesNotContain("its own speech detection", shared);
        var own = GateGuide.Describe(aware, GateGuide.VoiceCheck.Own);
        Assert.Contains("Uses its own speech detection", own);
        Assert.Contains("Place noise suppression first", GateGuide.Modes.Single(mode => mode.VoiceAware).Hint);
        foreach (var text in new[] { shared, own })
        {
            Assert.Contains("listens for speech", text);
            Assert.Contains("the beginning of a word may sound softer", text);
            Assert.Contains("20 ms", GateGuide.Modes.Single(mode => mode.VoiceAware).Hint);
        }
    }
}
