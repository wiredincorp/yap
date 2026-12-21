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
    public void Search_matches_names_groups_and_choices_and_groups_keep_plugin_order()
    {
        var lookahead = Param("Mode", 2, ["Zero latency", "Lookahead 5 ms", "Linear phase"], unit: "Processing");
        Assert.True(PluginParameterKinds.Matches(lookahead, "lookahead"));
        Assert.True(PluginParameterKinds.Matches(lookahead, "process"));
        Assert.False(PluginParameterKinds.Matches(lookahead, "release"));

        var groups = PluginParameterKinds.Groups([Param("In", 0), Param("Freq", 0, unit: "Band 1"), Param("Q", 0, unit: "Band 1"), Param("Out", 0)]);
        Assert.Equal([PluginParameterKinds.General, "Band 1"], groups.Select(g => g.Unit));
        Assert.Equal(["In", "Out"], groups[0].Parameters.Select(p => p.Title));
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
