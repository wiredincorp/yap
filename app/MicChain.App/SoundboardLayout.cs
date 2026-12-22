namespace MicChain.App;

/// <summary>How the soundboard shows its sounds: pads of three sizes, or a dense list.</summary>
public enum SoundboardViewMode { Small, Medium, Large, List }

public static class SoundboardViews
{
    public const SoundboardViewMode Default = SoundboardViewMode.Medium;

    /// <summary>The view saved in ui.json; anything unknown, or nothing (a ui.json from before views), is the default.</summary>
    public static SoundboardViewMode Parse(string? saved) =>
        Enum.TryParse<SoundboardViewMode>(saved, ignoreCase: true, out var mode) && Enum.IsDefined(mode) && !int.TryParse(saved, out _) ? mode : Default;

    /// <summary>The value written to ui.json: null for the default, so an untouched ui.json stays as it was.</summary>
    public static string? Saved(SoundboardViewMode mode) => mode == Default ? null : mode.ToString();

    public static string Title(SoundboardViewMode mode) => mode switch
    {
        SoundboardViewMode.Small => "Small pads",
        SoundboardViewMode.Large => "Large pads",
        SoundboardViewMode.List => "List",
        _ => "Medium pads",
    };

    /// <summary>The next pad size up or down (Ctrl+Plus, Ctrl+Minus); the list sits below Small.</summary>
    public static SoundboardViewMode Step(SoundboardViewMode mode, int by) => FromOrder(Math.Clamp(Order(mode) + by, 0, 3));

    private static int Order(SoundboardViewMode mode) => mode switch
    {
        SoundboardViewMode.List => 0,
        SoundboardViewMode.Small => 1,
        SoundboardViewMode.Medium => 2,
        _ => 3,
    };

    private static SoundboardViewMode FromOrder(int order) => order switch
    {
        0 => SoundboardViewMode.List,
        1 => SoundboardViewMode.Small,
        2 => SoundboardViewMode.Medium,
        _ => SoundboardViewMode.Large,
    };
}

public readonly record struct PadSlot(double X, double Y, double Width, double Height)
{
    public double CenterX => X + Width / 2;
    public double CenterY => Y + Height / 2;
}

/// <summary>
/// Where each pad sits for a width, in logical pixels (so the interface scale
/// is already in the width). Columns fill the width: each view has a smallest
/// pad width and pads grow up to the next column's worth, so a narrow laptop
/// window and a 4K window both end flush with the edge, and Large stays large
/// on a big screen.
/// </summary>
public sealed record PadGrid(int Columns, double ItemWidth, double ItemHeight, double ColumnGap, double RowGap)
{
    public static PadGrid For(SoundboardViewMode mode, double width)
    {
        width = double.IsFinite(width) ? Math.Max(0, width) : 0;
        // On very wide windows (a 4K screen) the smallest pad grows too, so
        // each size keeps about as many columns as it has at 1080p.
        var (minimum, gap, rowGap) = mode switch
        {
            SoundboardViewMode.Small => (Math.Max(116.0, width / 18), 8.0, 8.0),
            SoundboardViewMode.Large => (Math.Max(232.0, width / 8), 14.0, 14.0),
            SoundboardViewMode.List => (420.0, 12.0, 4.0),
            _ => (Math.Max(160.0, width / 12), 10.0, 10.0),
        };
        var columns = Math.Max(1, (int)Math.Floor((width + gap) / (minimum + gap)));
        if (mode == SoundboardViewMode.List) { columns = Math.Min(columns, 3); }
        var itemWidth = Math.Max(1, (width - gap * (columns - 1)) / columns);
        // Leave three full title lines above the footer containing the menu and playback controls.
        var itemHeight = mode switch
        {
            SoundboardViewMode.Small => Math.Clamp(itemWidth * 0.74, 96, 112),
            SoundboardViewMode.Large => Math.Clamp(itemWidth * 0.68, 150, 280),
            SoundboardViewMode.List => 52,
            _ => Math.Clamp(itemWidth * 0.66, 112, 168),
        };
        return new PadGrid(columns, itemWidth, Math.Round(itemHeight), gap, rowGap);
    }

    public PadSlot Slot(int index)
    {
        var column = index % Columns;
        var row = index / Columns;
        return new PadSlot(column * (ItemWidth + ColumnGap), row * (ItemHeight + RowGap), ItemWidth, ItemHeight);
    }

    public int Rows(int count) => count <= 0 ? 0 : (count + Columns - 1) / Columns;

    public double Height(int count) => count <= 0 ? 0 : Rows(count) * ItemHeight + (Rows(count) - 1) * RowGap;

    /// <summary>The slot a pad dragged to (x, y) lands in, one of the <paramref name="count"/> there are.</summary>
    public int IndexAt(double x, double y, int count)
    {
        if (count <= 1) { return 0; }
        var column = Math.Clamp((int)Math.Floor((x + ColumnGap / 2) / (ItemWidth + ColumnGap)), 0, Columns - 1);
        var row = Math.Clamp((int)Math.Floor((y + RowGap / 2) / (ItemHeight + RowGap)), 0, Rows(count) - 1);
        return Math.Clamp(row * Columns + column, 0, count - 1);
    }
}

/// <summary>Moving one item in a list, as a drag shows it before it is dropped.</summary>
public static class Reorder
{
    /// <summary>Where the item at <paramref name="index"/> shows while the one at <paramref name="from"/> is held over <paramref name="to"/>.</summary>
    public static int Shown(int index, int from, int to)
    {
        if (index == from) { return to; }
        if (from < to && index > from && index <= to) { return index - 1; }
        if (to < from && index >= to && index < from) { return index + 1; }
        return index;
    }

    /// <summary>
    /// Where a keyboard move (Ctrl+Shift+arrow) takes the item at <paramref name="index"/>:
    /// left and right by one, up and down by a row of <paramref name="columns"/>,
    /// held inside the list.
    /// </summary>
    public static int Step(int index, int count, int columns, int dx, int dy)
    {
        if (count <= 0) { return 0; }
        var to = index + dx + dy * Math.Max(1, columns);
        return Math.Clamp(to, 0, count - 1);
    }
}
