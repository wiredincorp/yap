using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// What the editor's info button explains: how to work the selected effect's
/// graph and knobs, then the shortcuts that work anywhere in yap.
/// </summary>
public static class EffectHelp
{
    public sealed record Tip(string Gesture, string Does);
    public sealed record Section(string Title, IReadOnlyList<Tip> Tips);

    /// <summary>One line on what the effect is for, shown above its tips.</summary>
    public static string Purpose(EffectKind kind) => kind switch
    {
        EffectKind.Gain => "Turns your voice up or down before the other effects.",
        EffectKind.HighPass => "Removes rumble, desk bumps and low hum below the cutoff.",
        EffectKind.Equalizer => "Shapes your tone with up to 16 bands. A dynamic band moves only when that part of your voice gets loud.",
        EffectKind.Gate => "Mutes the room between your words. Sound below the threshold is turned down to the floor.",
        EffectKind.Compressor => "Evens out loud and quiet speech. Sound above the threshold is turned down by the ratio.",
        EffectKind.Limiter => "Raises your level and holds every peak under the max level, so you never clip.",
        EffectKind.Plugin => "A VST3 or VST2 plugin. Use its own view, or the parameter list for yap's controls.",
        EffectKind.NoiseSuppression => "Removes steady background noise, like fans, hum and air conditioning, while you talk and between words. It adds no delay unless you choose More removal.",
        _ => "",
    };

    /// <summary>What the compressor's settings do, in plain words, under its graph.</summary>
    public static string DescribeCompressor(EffectConfig c)
    {
        var text = c.Ratio < 1.05f
            ? $"At 1:1 nothing is turned down yet. Raise the ratio to even out loud parts above {c.ThresholdDb:0} dB."
            : $"Above {c.ThresholdDb:0} dB your voice is turned down {c.Ratio:0.#}:1"
              + (c.GainDb >= 0.05f ? $", then raised {c.GainDb:0.#} dB." : c.GainDb <= -0.05f ? $", then lowered {-c.GainDb:0.#} dB." : ".");
        if (c.Mix <= 0.5f) { text += " Mix is fully dry, so you hear your voice untouched."; }
        else if (c.Mix < 99.5f) { text += $" Mix keeps {100 - c.Mix:0}% of your untouched voice."; }
        return text + " Drag across the graph to move the threshold.";
    }

    /// <summary>What the gate's settings do, in plain words, under its graph.</summary>
    public static string DescribeGate(EffectConfig c) =>
        $"Opens when you're louder than {c.ThresholdDb:0} dB and closes 6 dB lower (the dashed line). While closed, the room is "
        + (c.RangeDb <= -99.5f ? "silenced." : $"turned down {-c.RangeDb:0} dB.")
        + " Drag across the graph to move the threshold.";

    public static IReadOnlyList<Section> For(EffectKind kind)
    {
        var sections = new List<Section>();
        if (Graph(kind) is { Count: > 0 } graph) { sections.Add(new(kind is EffectKind.Limiter or EffectKind.NoiseSuppression ? "Level view" : "Graph", graph)); }
        if (kind == EffectKind.Plugin)
        {
            sections.Add(new("Plugin", (Tip[])[
                new("Parameters", "Switch between the plugin's own view and yap's parameter list"),
                new("Pop out", "Open the plugin in its own window; Dock brings it back"),
                new("Double-click a parameter", "Reset it to the plugin's default"),
            ]));
        }
        else
        {
            sections.Add(new("Knobs", (Tip[])[
                new("Drag up or down", "Turn the knob"),
                new("Shift + drag", "Fine control"),
                new("Double-click", "Reset to the default"),
                new("Click the value", "Type an exact number"),
                new("Scroll", "Nudge, when the knob has focus or with Shift or Ctrl held"),
                new("Arrow keys, Home, End", "Step, or jump to the lowest or highest value"),
            ]));
        }
        sections.Add(new("Anywhere in yap", Shortcuts));
        return sections;
    }

    public static IReadOnlyList<Tip> Shortcuts { get; } =
    (Tip[])[
        new("Ctrl + ,", "Open Settings"),
        new("Esc", "Close Add effect, presets or Settings"),
        new("Drag an effect", "Change the order of the chain"),
        new("Switch on an effect", "Turn it off or on"),
        new("⋯ on an effect", "Pop it out, move it or remove it"),
    ];

    private static IReadOnlyList<Tip> Graph(EffectKind kind) => kind switch
    {
        EffectKind.Equalizer =>
        (Tip[])[
            new("Double-click the graph", "Add a band there"),
            new("Drag a point", "Move its frequency and gain"),
            new("Shift + drag", "Fine control"),
            new("Alt + drag", "Set how far a dynamic band moves"),
            new("Scroll on a point", "Make the band wider or narrower (Q)"),
            new("Shift + scroll on a point", "Change a cut's slope, or a band's dynamic range"),
            new("Ctrl + click a point", "Turn the band off or on"),
            new("Double-click a point", "Reset its gain to 0 dB"),
            new("Right-click a point", "Change its shape"),
            new("Arrow keys", "Move the selected band (Shift for fine)"),
            new("Delete", "Remove the selected band"),
        ],
        EffectKind.HighPass =>
        (Tip[])[
            new("Drag the curve", "Set the cutoff frequency"),
            new("Shift + drag", "Fine control"),
            new("Shift + scroll", "Change the slope"),
        ],
        EffectKind.Gain =>
        (Tip[])[
            new("Drag the line", "Set the gain"),
            new("Shift + drag", "Fine control"),
        ],
        EffectKind.Gate or EffectKind.Compressor =>
        (Tip[])[
            new("Drag across the graph", "Set the threshold"),
            new("Shift + drag", "Fine control"),
        ],
        EffectKind.Limiter =>
        (Tip[])[
            new("Drag the line", "Set the max level"),
            new("Shift + drag", "Fine control"),
            new("Style", "Set loudness, max level and recovery in one click"),
        ],
        EffectKind.NoiseSuppression =>
        (Tip[])[
            new("Orange", "The noise being taken away, live"),
            new("Strength", "Light and Medium keep a little of the room; Full removes all the noise it can"),
            new("Maximum reduction", "Set exactly how far the noise is turned down"),
            new("Mode", "No added delay keeps your voice in time. More removal and High quality clear more noise, but delay your voice"),
        ],
        _ => [],
    };
}
