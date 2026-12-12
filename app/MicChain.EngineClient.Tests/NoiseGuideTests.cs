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
        Assert.Equal("Little or no reduction", NoiseGuide.Removing(true, -0.4f));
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
    public void No_delay_is_the_default_and_each_mode_says_what_it_trades()
    {
        Assert.False(Suppressor.Inline);
        Assert.False(NoiseGuide.Modes[0].Inline);
        Assert.Equal("No added delay", NoiseGuide.Modes[0].Name);
        var inline = NoiseGuide.Modes.Single(mode => mode.Inline);
        Assert.Contains("+20 ms", inline.Name);
        Assert.Contains("more noise", inline.Hint);
        Assert.Contains("20 ms later", inline.Hint);
        Assert.Contains("no delay", NoiseGuide.Modes[0].Hint, StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public void The_row_and_description_show_inline_mode_and_its_delay()
    {
        Assert.Equal("Full", NoiseGuide.Summary(Suppressor));
        Assert.Equal("Full · More removal", NoiseGuide.Summary(Suppressor with { Inline = true }));
        Assert.Equal("Up to 24 dB · More removal", NoiseGuide.Summary(Suppressor with { Inline = true, RangeDb = -24 }));
        // The row's delay mark: 20 ms while it runs inline, nothing otherwise.
        Assert.Equal(20, NoiseGuide.DelayMs(Suppressor with { Inline = true }, chainBypassed: false));
        Assert.Equal("+20 ms", PluginPresentation.RowDelay(NoiseGuide.DelayMs(Suppressor with { Inline = true }, false)));
        Assert.Equal(0, NoiseGuide.DelayMs(Suppressor, chainBypassed: false));
        Assert.Equal(0, NoiseGuide.DelayMs(Suppressor with { Inline = true, Enabled = false }, chainBypassed: false));
        Assert.Equal(0, NoiseGuide.DelayMs(Suppressor with { Inline = true }, chainBypassed: true));
        Assert.EndsWith("about 20 ms later, for more removal around words.", NoiseGuide.Describe(Suppressor with { Inline = true }));
    }

    [Fact]
    public void Inline_mode_is_offered_by_engines_that_run_it_and_kept_where_it_is_on()
    {
        string[] capable = [NoiseGuide.Capability, NoiseGuide.InlineCapability];
        Assert.True(NoiseGuide.InlineOffered(capable, Suppressor));
        Assert.False(NoiseGuide.InlineOffered([NoiseGuide.Capability], Suppressor));
        Assert.False(NoiseGuide.InlineOffered(null, Suppressor));
        Assert.True(NoiseGuide.InlineOffered(null, Suppressor with { Inline = true }));
    }

    [Fact]
    public void Inline_is_sent_only_when_on_so_older_engines_read_the_chain()
    {
        var off = JsonSerializer.Serialize(new ChainConfig(false, [Suppressor]), EngineJsonContext.Default.ChainConfig);
        Assert.DoesNotContain("inline", off, StringComparison.OrdinalIgnoreCase);
        var on = JsonSerializer.Serialize(new ChainConfig(false, [Suppressor with { Inline = true }]), EngineJsonContext.Default.ChainConfig);
        Assert.Contains("\"inline\":true", on);
        Assert.True(JsonSerializer.Deserialize(on, EngineJsonContext.Default.ChainConfig)!.Effects[0].Inline);
        Assert.False(JsonSerializer.Deserialize(off, EngineJsonContext.Default.ChainConfig)!.Effects[0].Inline);
        Assert.NotEqual(Suppressor, Suppressor with { Inline = true });
    }

    [Fact]
    public void High_quality_says_what_it_costs_and_is_offered_by_engines_that_run_it()
    {
        var high = NoiseGuide.Modes.Single(mode => mode.HighQuality);
        Assert.Contains("+55 ms", high.Name);
        Assert.Contains("CPU", high.Hint);
        Assert.Contains("55 ms later", high.Hint);
        Assert.False(Suppressor.HighQuality);

        string[] inlineOnly = [NoiseGuide.Capability, NoiseGuide.InlineCapability];
        string[] all = [.. inlineOnly, NoiseGuide.HighQualityCapability];
        Assert.DoesNotContain(NoiseGuide.ModesFor(inlineOnly, Suppressor), mode => mode.HighQuality);
        Assert.Equal(3, NoiseGuide.ModesFor(all, Suppressor).Count);
        Assert.Empty(NoiseGuide.ModesFor([NoiseGuide.Capability], Suppressor));
        // A chain already in High quality keeps the choice, so it can be turned off.
        Assert.Equal(3, NoiseGuide.ModesFor(null, Suppressor with { HighQuality = true }).Count);
    }

    [Fact]
    public void Each_mode_sets_and_recognises_its_own_flags()
    {
        var (none, inline, high) = (NoiseGuide.Modes[0], NoiseGuide.Modes[1], NoiseGuide.Modes[2]);
        var set = high.Apply(Suppressor with { Inline = true });
        Assert.True(set.HighQuality);
        Assert.False(set.Inline);
        Assert.True(high.Matches(set));
        Assert.False(inline.Matches(set));
        // High quality wins over an inline flag a chain may still carry.
        Assert.True(high.Matches(Suppressor with { Inline = true, HighQuality = true }));
        Assert.False(inline.Matches(Suppressor with { Inline = true, HighQuality = true }));
        var back = none.Apply(set);
        Assert.False(back.HighQuality || back.Inline);
        Assert.True(none.Matches(back));
    }

    [Fact]
    public void The_row_and_description_show_high_quality_and_its_delay()
    {
        var high = Suppressor with { HighQuality = true };
        Assert.Equal("Full · High quality", NoiseGuide.Summary(high));
        Assert.Equal(55, NoiseGuide.DelayMs(high, chainBypassed: false));
        Assert.Equal(55, NoiseGuide.DelayMs(high with { Inline = true }, chainBypassed: false));
        Assert.Equal("+55 ms", PluginPresentation.RowDelay(NoiseGuide.DelayMs(high, false)));
        Assert.Equal(0, NoiseGuide.DelayMs(high with { Enabled = false }, chainBypassed: false));
        Assert.Equal(0, NoiseGuide.DelayMs(high, chainBypassed: true));
        Assert.Contains("about 55 ms later", NoiseGuide.Describe(high));
    }

    [Fact]
    public void High_quality_is_sent_only_when_on_so_older_engines_read_the_chain()
    {
        var off = JsonSerializer.Serialize(new ChainConfig(false, [Suppressor]), EngineJsonContext.Default.ChainConfig);
        Assert.DoesNotContain("highQuality", off);
        var on = JsonSerializer.Serialize(new ChainConfig(false, [Suppressor with { HighQuality = true }]), EngineJsonContext.Default.ChainConfig);
        Assert.Contains("\"highQuality\":true", on);
        Assert.True(JsonSerializer.Deserialize(on, EngineJsonContext.Default.ChainConfig)!.Effects[0].HighQuality);
        Assert.NotEqual(Suppressor, Suppressor with { HighQuality = true });
    }

    [Fact]
    public void It_is_sent_to_the_engine_by_its_protocol_name()
    {
        var json = JsonSerializer.Serialize(Suppressor);
        Assert.Contains("\"noiseSuppression\"", json);
        Assert.Equal(EffectKind.NoiseSuppression, JsonSerializer.Deserialize<EffectConfig>(json)!.Kind);
    }
}
