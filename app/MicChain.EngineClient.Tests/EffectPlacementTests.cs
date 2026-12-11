using MicChain.App;
using Xunit;
using static MicChain.EngineClient.EffectKind;

namespace MicChain.EngineClient.Tests;

public sealed class EffectPlacementTests
{
    private static int Place(params EffectKind[] chain) => EffectPlacement.InsertIndex(chain, NoiseSuppression);

    [Theory]
    [InlineData(Gain)]
    [InlineData(HighPass)]
    [InlineData(Equalizer)]
    [InlineData(Gate)]
    [InlineData(Compressor)]
    [InlineData(Limiter)]
    [InlineData(Plugin)]
    public void Other_effects_still_go_at_the_end(EffectKind kind)
    {
        EffectKind[] chain = [HighPass, Gate, Equalizer, Compressor, Limiter];
        Assert.Equal(chain.Length, EffectPlacement.InsertIndex(chain, kind));
    }

    [Fact]
    public void An_empty_chain_takes_it_first() => Assert.Equal(0, Place());

    [Fact]
    public void It_goes_after_the_high_pass_and_before_the_compressor()
    {
        // Clean voice: High-pass, EQ, Compressor, Limiter.
        Assert.Equal(1, Place(HighPass, Equalizer, Compressor, Limiter));
        Assert.Equal(1, Place(HighPass, Compressor));
        Assert.Equal(1, Place(HighPass));
    }

    [Fact]
    public void It_goes_before_a_gate_so_the_gate_hears_the_cleaned_voice()
    {
        // Broadcast and Game chat: High-pass, Gate, EQ, Compressor, Limiter.
        Assert.Equal(1, Place(HighPass, Gate, Equalizer, Compressor, Limiter));
    }

    [Fact]
    public void Effects_in_front_of_the_high_pass_stay_in_front()
    {
        Assert.Equal(3, Place(Gain, Plugin, HighPass, Equalizer, Compressor));
    }

    [Fact]
    public void With_two_high_passes_it_goes_after_the_second()
    {
        Assert.Equal(3, Place(HighPass, Equalizer, HighPass, Compressor));
    }

    [Fact]
    public void Without_a_high_pass_it_goes_before_the_first_level_effect()
    {
        Assert.Equal(2, Place(Gain, Equalizer, Compressor, Limiter));
        Assert.Equal(1, Place(Equalizer, Gate, Compressor));
        Assert.Equal(0, Place(Limiter));
    }

    [Fact]
    public void A_high_pass_after_the_compressor_does_not_pull_it_past_the_compressor()
    {
        Assert.Equal(1, Place(Equalizer, Compressor, HighPass, Limiter));
    }

    [Fact]
    public void Without_a_high_pass_or_level_effect_it_goes_at_the_end()
    {
        Assert.Equal(3, Place(Gain, Equalizer, Plugin));
    }

    [Fact]
    public void Every_starter_preset_with_a_suppressor_has_it_where_add_effect_would_put_it()
    {
        var found = false;
        foreach (var starter in StarterPresets.All)
        {
            var kinds = starter.Chain.Effects.Select(e => e.Kind).ToList();
            var index = kinds.IndexOf(NoiseSuppression);
            if (index < 0) { continue; }
            found = true;
            kinds.RemoveAt(index);
            Assert.Equal(index, EffectPlacement.InsertIndex(kinds, NoiseSuppression));
        }
        Assert.True(found);
    }

    [Fact]
    public void Adding_it_to_each_starter_moves_no_existing_effect()
    {
        foreach (var starter in StarterPresets.All)
        {
            var kinds = starter.Chain.Effects.Select(e => e.Kind).Where(k => k != NoiseSuppression).ToList();
            var index = EffectPlacement.InsertIndex(kinds, NoiseSuppression);
            var added = kinds.ToList(); added.Insert(index, NoiseSuppression);
            Assert.Equal(kinds, added.Where(k => k != NoiseSuppression));
            if (kinds.Contains(HighPass)) { Assert.Equal(HighPass, added[index - 1]); }
            if (kinds.Contains(Compressor)) { Assert.True(index < added.IndexOf(Compressor)); }
        }
    }
}
