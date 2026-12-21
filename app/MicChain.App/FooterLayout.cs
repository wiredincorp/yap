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
    public const string Meters = "meters", Input = "input", VirtualMic = "virtualmic", Status = "status", Headphones = "headphones", Presets = "presets", Transport = "transport";

    /// <summary>
    /// The output picker's id before it joined the status button. A saved order
    /// that has it puts the status button in its place.
    /// </summary>
    internal const string LegacyOutput = "output";

    /// <summary>
    /// Every part in its default order: what each targets, from the mic to
    /// what you hear. Presets show in the footer of narrow windows only;
    /// headphone EQ only while it is on or its page is open.
    /// </summary>
    public static IReadOnlyList<string> Default { get; } = (string[])[Meters, Input, VirtualMic, Status, Headphones, Presets, Transport];

    /// <summary>
    /// The order before the virtual mic left the output button. Parts a saved
    /// order lacks go back to their place in this one, so a footer arranged
    /// then keeps its arrangement; the virtual mic then joins just before the
    /// output button it came from.
    /// </summary>
    private static IReadOnlyList<string> BeforeVirtualMic { get; } = Default.Where(id => id != VirtualMic).ToList();

    /// <summary>The parts that can be in the footer whatever page is open: at least one of them stays shown.</summary>
    private static IReadOnlyList<string> Lasting { get; } = Default.Where(id => id != Headphones).ToList();

    /// <summary>A saved order made whole: known parts only, each once, the rest in their default places.</summary>
    public static IReadOnlyList<string> Order(IEnumerable<string>? saved)
    {
        var order = new List<string>();
        foreach (var saving in saved ?? [])
        {
            var id = saving == LegacyOutput ? Status : saving;
            if (Default.Contains(id) && !order.Contains(id)) { order.Add(id); }
        }
        for (var i = 0; i < BeforeVirtualMic.Count; i++)
        {
            if (!order.Contains(BeforeVirtualMic[i])) { order.Insert(Math.Min(i, order.Count), BeforeVirtualMic[i]); }
        }
        if (!order.Contains(VirtualMic)) { order.Insert(order.IndexOf(Status), VirtualMic); }
        return order;
    }

    /// <summary>The known parts of a saved hidden list, each once. Hiding everything is not kept.</summary>
    public static IReadOnlyList<string> Hidden(IEnumerable<string>? saved)
    {
        var hidden = (saved ?? []).Where(Default.Contains).Distinct().ToList();
        return Lasting.All(hidden.Contains) ? [] : hidden;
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
    /// lasting part left showing cannot be hidden, so the footer (and its
    /// menu, which brings parts back) never disappears.
    /// </summary>
    public static IReadOnlyList<string> SetShown(IReadOnlyList<string> hidden, string id, bool shown)
    {
        if (!Default.Contains(id)) { return hidden; }
        var next = hidden.Where(h => h != id).ToList();
        if (!shown) { next.Add(id); }
        return Lasting.All(next.Contains) ? hidden : next;
    }

    /// <summary>Whether hiding <paramref name="id"/> would leave nothing to show.</summary>
    public static bool IsLastShown(IReadOnlyList<string> hidden, string id) =>
        Lasting.Contains(id) && !hidden.Contains(id) && Lasting.Count(part => !hidden.Contains(part)) == 1;

    /// <summary>
    /// Which parts the footer has in a layout: narrow (tabbed) windows keep
    /// devices and status in the Routing view.
    /// </summary>
    public static bool AppliesTo(string id, bool tabs) => tabs
        ? id is Meters or Presets or Headphones or Transport
        : id is not Presets;

    /// <summary>
    /// The parts to lay out, in order: those of this layout that are not hidden.
    /// <paramref name="headphones"/> says whether headphone EQ has a place now
    /// (its page is open, or, in wide windows, it is on). In narrow windows it
    /// takes the presets' place, which belong to the microphone's chain.
    /// </summary>
    public static IReadOnlyList<string> Visible(IEnumerable<string>? order, IEnumerable<string>? hidden, bool tabs, bool headphones = false)
    {
        var hide = Hidden(hidden);
        return Order(order).Where(id => AppliesTo(id, tabs) && !hide.Contains(id)
            && (id != Headphones || headphones)
            && !(id == Presets && tabs && headphones)).ToList();
    }

    public static string Label(string id) => id switch
    {
        Meters => "Level meters",
        Input => "Microphone",
        VirtualMic => "Virtual mic",
        Status => "Output and delay",
        Headphones => "Headphone EQ",
        Presets => "Presets",
        Transport => "Play, mute and monitor",
        _ => id,
    };

    /// <summary>Where a part shows, for parts that are not in every layout's footer.</summary>
    public static string? Where(string id) => id switch
    {
        Input or VirtualMic or Status => "Wide windows",
        Headphones => "While it is on, or on the Headphones page",
        Presets => "Narrow windows",
        _ => null,
    };
}
