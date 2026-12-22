using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class ParameterScaleTests
{
    [Theory]
    [InlineData(-60, 24)]
    [InlineData(-12, 24)]
    [InlineData(-30, 30)]
    public void Zero_points_straight_up_on_a_bipolar_knob(double min, double max)
    {
        Assert.Equal(0.5, ParameterScale.ToNorm(0, min, max, logarithmic: false, bipolar: true), 6);
        Assert.Equal(0, ParameterScale.FromNorm(0.5, min, max, logarithmic: false, bipolar: true), 6);
        Assert.Equal(0, ParameterScale.ToNorm(min, min, max, false, true), 6);
        Assert.Equal(1, ParameterScale.ToNorm(max, min, max, false, true), 6);
    }

    [Theory]
    [InlineData(-60, 24, -18)]
    [InlineData(-60, 24, 6.5)]
    [InlineData(-12, 24, -3)]
    public void Values_survive_a_round_trip(double min, double max, double value) =>
        Assert.Equal(value, ParameterScale.FromNorm(ParameterScale.ToNorm(value, min, max, false, true), min, max, false, true), 6);

    [Fact]
    public void Ranges_that_are_not_bipolar_scale_as_before() =>
        Assert.Equal(EffectResponse.ToSlider(-20, -60, 0, false), ParameterScale.ToNorm(-20, -60, 0, false, false), 9);
}

public sealed class CompressorGuideTests
{
    private static readonly EffectConfig Compressor = new() { Kind = EffectKind.Compressor };

    [Fact]
    public void Each_style_applies_with_auto_makeup_and_is_recognised()
    {
        foreach (var style in CompressorGuide.Styles)
        {
            var applied = CompressorGuide.Apply(Compressor, style);
            Assert.Same(style, CompressorGuide.Match(applied));
            Assert.True(CompressorGuide.HasAutoMakeup(applied));
            Assert.Null(CompressorGuide.Match(applied with { Ratio = style.Ratio + 1 }));
        }
    }

    [Fact]
    public void Makeup_restores_what_a_speaking_peak_loses()
    {
        // -12 dB peak, -24 threshold, 4:1: 12 dB over becomes 3, so 9 dB comes back.
        Assert.Equal(9, CompressorGuide.AutoMakeup(Compressor with { ThresholdDb = -24, Ratio = 4 }));
        Assert.Equal(0, CompressorGuide.AutoMakeup(Compressor with { ThresholdDb = -6, Ratio = 8 }));
        Assert.Equal(0, CompressorGuide.AutoMakeup(Compressor with { ThresholdDb = -40, Ratio = 1 }));
        Assert.Equal(24, CompressorGuide.AutoMakeup(Compressor with { ThresholdDb = -60, Ratio = 20 }));
    }
}

[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class StarterPresetTests
{
    [Fact]
    public void Names_are_unique_and_every_preset_says_what_it_is_for()
    {
        Assert.Equal(StarterPresets.All.Count, StarterPresets.All.Select(s => s.Name).Distinct().Count());
        Assert.All(StarterPresets.All, starter => Assert.False(string.IsNullOrWhiteSpace(starter.Description)));
        Assert.All(StarterPresets.All, starter => Assert.True(starter.Chain.Effects.Count <= 16));
        Assert.All(StarterPresets.All.SelectMany(s => s.Chain.Effects).Where(e => e.Bands is not null),
            eq => Assert.True(eq.Bands!.Count <= EqLimits.MaxBands));
    }

    /// <summary>The preset menu, Ctrl+K and the setup guide all list the presets in this order.</summary>
    [Fact]
    public void Start_fresh_comes_first_and_is_an_empty_chain()
    {
        var first = StarterPresets.All[0];
        Assert.Equal("Start fresh", first.Name);
        Assert.Empty(first.Chain.Effects);
        Assert.All(StarterPresets.All.Skip(1), starter => Assert.NotEmpty(starter.Chain.Effects));
    }

    /// <summary>The engine checks every value: a built-in preset it refuses would fail to load.</summary>
    [Fact]
    public async Task The_engine_accepts_every_built_in_preset_as_written()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(new()
        {
            PipeName = $"MicChain.Engine.test.{Environment.ProcessId}.{Guid.NewGuid():N}",
            Ephemeral = true,
            ExitWhenIdle = true,
        });
        foreach (var starter in StarterPresets.All)
        {
            var state = await engine.SetChainAsync(starter.Chain);
            Assert.Equal(starter.Chain.Effects, state.Settings.Chain!.Effects);
        }
    }
}

public sealed class CommandSearchTests
{
    private static Command C(string title, string section = "Test", string detail = "", string keywords = "") =>
        new(title, section, "", () => { }, detail, keywords);

    [Fact]
    public void An_empty_search_keeps_the_given_order()
    {
        var commands = new[] { C("Gate"), C("Compressor"), C("Limiter") };
        Assert.Equal(commands, CommandSearch.Find(commands, "  "));
    }

    [Fact]
    public void Names_that_start_with_the_search_come_before_ones_found_by_their_detail()
    {
        var commands = new[]
        {
            C("Clean voice", detail: "gentle compression"),
            C("Vocal compressor"),
            C("Compressor", "Add effect"),
            C("Gate"),
        };
        var found = CommandSearch.Find(commands, "comp").Select(c => c.Title).ToArray();
        Assert.Equal(["Compressor", "Vocal compressor", "Clean voice"], found);
    }

    [Fact]
    public void Every_word_must_match_and_dashes_and_spaces_are_ignored()
    {
        var commands = new[] { C("Pro-Q 3", "Add plugin", "FabFilter · EQ"), C("Pro-C 2", "Add plugin", "FabFilter · Dynamics"), C("CL 1B", "Add plugin", "Tube-Tech") };
        Assert.Equal(["Pro-Q 3"], CommandSearch.Find(commands, "fabfilter proq").Select(c => c.Title));
        Assert.Equal(["CL 1B"], CommandSearch.Find(commands, "tubetech").Select(c => c.Title));
        Assert.Empty(CommandSearch.Find(commands, "valhalla"));
    }

    [Fact]
    public void Keywords_find_a_command_without_being_shown()
    {
        var commands = new[] { C("Virtual microphone", "Settings", keywords: "cable voicemeeter"), C("Gate") };
        Assert.Equal(["Virtual microphone"], CommandSearch.Find(commands, "voicemeeter").Select(c => c.Title));
    }

    [Fact]
    public void Ties_keep_in_chain_instances_ahead_of_recent_and_library_plugins()
    {
        var commands = new[]
        {
            C("Mic", "Effects on your voice", "Ctrl+1"),
            C("Settings", "Customize yap", "Ctrl+,"),
            C("RC-20 Retro Color", "In chain · 1", "XLN Audio"),
            C("RC-20 Retro Color", "In chain · 2", "XLN Audio"),
            C("RC-20 Retro Color", "Add recent", "XLN Audio · Effect · VST3"),
            C("RC-20 Retro Color", "Add plugin", "XLN Audio · Effect · VST3"),
        };
        var found = CommandSearch.Find(commands, "rc20").Select(c => c.Section).ToArray();
        Assert.Equal(["In chain · 1", "In chain · 2", "Add recent", "Add plugin"], found);
    }

    [Fact]
    public void Shortcuts_in_detail_remain_searchable()
    {
        var commands = new[]
        {
            C("Mic", "Effects on your voice", "Ctrl+1"),
            C("Headphones", "Effects on what you hear", "Ctrl+4"),
            C("Settings", "Customize yap", "Ctrl+,"),
        };
        Assert.Equal(["Headphones"], CommandSearch.Find(commands, "ctrl+4").Select(c => c.Title));
    }
}
