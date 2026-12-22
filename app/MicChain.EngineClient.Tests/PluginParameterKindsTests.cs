using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class PluginParameterKindsTests
{
    private static PluginParameter Param(string title, int steps, IReadOnlyList<string>? names = null, bool readOnly = false, string unit = "") =>
        new(1, title, "", steps, 0, 0, "", readOnly, false, false, true, names is not null, names, unit);

    [Fact]
    public void Each_parameter_gets_the_control_that_suits_it()
    {
        Assert.Equal(ParameterControlKind.Text, PluginParameterKinds.Kind(Param("Latency", 0, readOnly: true)));
        Assert.Equal(ParameterControlKind.Toggle, PluginParameterKinds.Kind(Param("Bypass", 1, ["Off", "On"])));
        Assert.Equal(ParameterControlKind.Choice, PluginParameterKinds.Kind(Param("Mode", 2, ["Clean", "Warm", "Hot"])));
        // An older engine sends no names: a short list steps, a long one slides.
        Assert.Equal(ParameterControlKind.Stepper, PluginParameterKinds.Kind(Param("Mode", 2)));
        Assert.Equal(ParameterControlKind.Slider, PluginParameterKinds.Kind(Param("Semitones", 48)));
        Assert.Equal(ParameterControlKind.Slider, PluginParameterKinds.Kind(Param("Gain", 0)));
        // Names that do not cover every step are not trusted for a dropdown.
        Assert.Equal(ParameterControlKind.Stepper, PluginParameterKinds.Kind(Param("Mode", 3, ["A", "B"])));
    }

    [Fact]
    public void Steps_map_to_normalized_values_and_back()
    {
        Assert.Equal(0, PluginParameterKinds.StepIndex(0.1, 4));
        Assert.Equal(2, PluginParameterKinds.StepIndex(0.5, 4));
        Assert.Equal(4, PluginParameterKinds.StepIndex(1.2, 4));
        Assert.Equal(0.75, PluginParameterKinds.StepValue(3, 4));
        Assert.Equal(1, PluginParameterKinds.StepValue(9, 4));
    }

    [Fact]
    public void Percent_entry_preserves_precision_and_snaps_discrete_sliders()
    {
        Assert.True(PluginParameterKinds.TryParsePercent(" 37.125 % ", 0, out var precise));
        Assert.Equal(0.37125, precise, 9);
        Assert.True(PluginParameterKinds.TryParsePercent("34", 48, out var stepped));
        Assert.Equal(16.0 / 48, stepped);
        foreach (var invalid in new[] { "-1", "101", "NaN", "2 kHz", "10%%", "" })
        {
            Assert.False(PluginParameterKinds.TryParsePercent(invalid, 0, out _));
        }
    }

    [Fact]
    public void Value_labels_prefer_plugin_text_then_names_and_fallbacks()
    {
        var mode = Param("Mode", 1, ["Pre", "Post"]);
        Assert.Equal("After", PluginParameterKinds.Display(mode, 1, "After"));
        Assert.Equal("Post", PluginParameterKinds.Display(mode, 1, null));
        Assert.Equal("Off", PluginParameterKinds.Display(Param("Enable", 1), 0, ""));
        Assert.Equal("25%", PluginParameterKinds.Display(Param("Tone", 0), 0.25, " "));
    }

    [Fact]
    public void Search_matches_names_groups_and_choices_and_groups_keep_plugin_order()
    {
        var lookahead = Param("Mode", 2, ["Zero latency", "Lookahead 5 ms", "Linear phase"], unit: "Processing");
        Assert.True(PluginParameterKinds.Matches(lookahead, "lookahead"));
        Assert.True(PluginParameterKinds.Matches(lookahead, "process"));
        Assert.True(PluginParameterKinds.Matches(lookahead, "process latency"));
        Assert.True(PluginParameterKinds.Matches(Param("Cutoff", 0) with { Units = "Hz" }, "hz cut"));
        Assert.False(PluginParameterKinds.Matches(lookahead, "release"));

        var groups = PluginParameterKinds.Groups([Param("In", 0), Param("Freq", 0, unit: "Band 1"), Param("Q", 0, unit: "Band 1"), Param("Out", 0)]);
        Assert.Equal([PluginParameterKinds.General, "Band 1"], groups.Select(g => g.Unit));
        Assert.Equal(["In", "Out"], groups[0].Parameters.Select(p => p.Title));
    }

    [Fact]
    public void Prefix_grouping_organizes_unitless_plugins_and_shortens_labels()
    {
        var rc20 = new[]
        {
            Param("Magnitude", 0),
            Param("NOIS Amount", 0), Param("NOIS Tone", 0), Param("NOIS Duck", 0),
            Param("DIGI Amount", 0), Param("DIGI Mix", 0),
            Param("SPAC Decay", 0), Param("SPAC PreDelay", 0),
        };
        var groups = PluginParameterKinds.Groups(rc20);
        Assert.Equal([PluginParameterKinds.General, "NOIS", "DIGI", "SPAC"], groups.Select(g => g.Unit));
        Assert.Equal(["Magnitude"], groups[0].Parameters.Select(p => p.Title));
        Assert.Equal(["Amount", "Tone", "Duck"], groups[1].Parameters.Select(p => PluginParameterKinds.ShortTitle(p, "NOIS")));

        // Explicit delimiter prefixes work even on smaller plugins.
        var banded = new[]
        {
            Param("Band 1: Freq", 0), Param("Band 1: Gain", 0),
            Param("Band 2: Freq", 0), Param("Band 2: Gain", 0),
        };
        var bandGroups = PluginParameterKinds.Groups(banded);
        Assert.Equal(["Band 1", "Band 2"], bandGroups.Select(g => g.Unit));
        Assert.Equal("Freq", PluginParameterKinds.ShortTitle(banded[0], "Band 1"));

        // Small flat plugins without delimiter prefixes stay in a single General group.
        var small = new[] { Param("Input Gain", 0), Param("Input Pan", 0), Param("Output Gain", 0), Param("Output Pan", 0) };
        Assert.Single(PluginParameterKinds.Groups(small));

        // ShortTitle never strips a partial word or returns an empty label.
        Assert.Equal("NOISE", PluginParameterKinds.ShortTitle(Param("NOISE", 0), "NOIS"));
        Assert.Equal("NOIS", PluginParameterKinds.ShortTitle(Param("NOIS", 0), "NOIS"));
        Assert.Equal("Magnitude", PluginParameterKinds.ShortTitle(Param("Magnitude", 0), PluginParameterKinds.General));
    }

    [Fact]
    public void Percent_format_round_trips_through_parser()
    {
        var text = PluginParameterKinds.FormatPercent(0.375);
        Assert.True(PluginParameterKinds.TryParsePercent(text, 0, out var parsed));
        Assert.Equal(0.375, parsed, 6);
    }

    [Fact]
    public void Older_engines_parameter_lists_still_read()
    {
        const string json = """{"parameters":[{"id":3,"title":"Mode","units":"","stepCount":2,"defaultValue":0,"value":0.5,"text":"Warm","readOnly":false,"hidden":false,"bypass":false,"canAutomate":true}]}""";
        var list = System.Text.Json.JsonSerializer.Deserialize(json, EngineJsonContext.Default.PluginParameterList)!;
        var mode = Assert.Single(list.Parameters);
        Assert.Null(mode.Steps);
        Assert.Equal("", mode.Unit);
        Assert.Equal(ParameterControlKind.Stepper, PluginParameterKinds.Kind(mode));

        const string current = """{"parameters":[{"id":3,"title":"Mode","units":"","stepCount":2,"defaultValue":0,"value":0.5,"text":"Warm","readOnly":false,"hidden":false,"bypass":false,"canAutomate":true,"isList":true,"steps":["Clean","Warm","Hot"],"unit":"Drive"}]}""";
        mode = Assert.Single(System.Text.Json.JsonSerializer.Deserialize(current, EngineJsonContext.Default.PluginParameterList)!.Parameters);
        Assert.Equal(["Clean", "Warm", "Hot"], mode.Steps);
        Assert.Equal("Drive", mode.Unit);
        Assert.True(mode.IsList);
        Assert.Equal(ParameterControlKind.Choice, PluginParameterKinds.Kind(mode));
    }
}
