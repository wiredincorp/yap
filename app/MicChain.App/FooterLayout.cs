namespace MicChain.App;

/// <summary>
/// The order of the footer's parts and which of them are hidden, as saved in
/// <see cref="UiPreferences.FooterOrder"/> and <see cref="UiPreferences.FooterHidden"/>.
/// Saved lists are only a wish: unknown parts are dropped, repeats are ignored,
/// and parts the list does not mention (a newer version's, or a missing list)
/// go back to their default place.
/// </summary>
public static class FooterLayout
{
    public const string Meters = "meters", Input = "input", Output = "output", Status = "status", Presets = "presets", Transport = "transport";

    /// <summary>Every part in its default order. Presets show in the footer of narrow windows only.</summary>
    public static IReadOnlyList<string> Default { get; } = (string[])[Meters, Input, Output, Status, Presets, Transport];

    /// <summary>A saved order made whole: known parts only, each once, the rest in their default places.</summary>
    public static IReadOnlyList<string> Order(IEnumerable<string>? saved)
    {
        var order = new List<string>();
        foreach (var id in saved ?? [])
        {
            if (Default.Contains(id) && !order.Contains(id)) { order.Add(id); }
        }
        for (var i = 0; i < Default.Count; i++)
        {
            if (!order.Contains(Default[i])) { order.Insert(Math.Min(i, order.Count), Default[i]); }
        }
        return order;
    }

    /// <summary>The known parts of a saved hidden list, each once. Hiding everything is not kept.</summary>
    public static IReadOnlyList<string> Hidden(IEnumerable<string>? saved)
    {
        var hidden = (saved ?? []).Where(Default.Contains).Distinct().ToList();
        return hidden.Count == Default.Count ? [] : hidden;
    }

    /// <summary>What to save: null for the default order or nothing hidden, so a later default still applies.</summary>
    public static string[]? Saved(IReadOnlyList<string> order) => order.SequenceEqual(Default) ? null : [.. order];
    public static string[]? SavedHidden(IReadOnlyList<string> hidden) => hidden.Count == 0 ? null : [.. hidden];

    public static bool IsDefault(IEnumerable<string>? order, IEnumerable<string>? hidden) =>
        Order(order).SequenceEqual(Default) && Hidden(hidden).Count == 0;

    /// <summary>The order with <paramref name="id"/> moved to <paramref name="index"/>.</summary>
    public static IReadOnlyList<string> Move(IReadOnlyList<string> order, string id, int index)
    {
        var moved = order.ToList();
        if (!moved.Remove(id)) { return order; }
        moved.Insert(Math.Clamp(index, 0, moved.Count), id);
        return moved;
    }

    /// <summary>
    /// The hidden list with <paramref name="id"/> shown or hidden. The last
    /// part left showing cannot be hidden, so the footer (and its menu, which
    /// brings parts back) never disappears.
    /// </summary>
    public static IReadOnlyList<string> SetShown(IReadOnlyList<string> hidden, string id, bool shown)
    {
        if (!Default.Contains(id)) { return hidden; }
        var next = hidden.Where(h => h != id).ToList();
        if (!shown) { next.Add(id); }
        return next.Count == Default.Count ? hidden : next;
    }

    /// <summary>Whether hiding <paramref name="id"/> would leave nothing to show.</summary>
    public static bool IsLastShown(IReadOnlyList<string> hidden, string id) =>
        !hidden.Contains(id) && hidden.Count == Default.Count - 1;

    /// <summary>Which parts the footer has in a layout: narrow (tabbed) windows keep devices and status in the Routing view.</summary>
    public static bool AppliesTo(string id, bool tabs) => tabs
        ? id is Meters or Presets or Transport
        : id is not Presets;

    /// <summary>The parts to lay out, in order: those of this layout that are not hidden.</summary>
    public static IReadOnlyList<string> Visible(IEnumerable<string>? order, IEnumerable<string>? hidden, bool tabs)
    {
        var hide = Hidden(hidden);
        return Order(order).Where(id => AppliesTo(id, tabs) && !hide.Contains(id)).ToList();
    }

    public static string Label(string id) => id switch
    {
        Meters => "Level meters",
        Input => "Input device",
        Output => "Output device",
        Status => "Virtual mic and stream status",
        Presets => "Presets",
        Transport => "Play, mute and monitor",
        _ => id,
    };

    /// <summary>Where a part shows, for parts that are not in every layout's footer.</summary>
    public static string? Where(string id) => id switch
    {
        Input or Output or Status => "Wide windows",
        Presets => "Narrow windows",
        _ => null,
    };
}
