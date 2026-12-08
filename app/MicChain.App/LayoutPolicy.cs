namespace MicChain.App;

/// <summary>Policy consumes effective XAML pixels, after Windows DPI scaling.</summary>
public sealed record LayoutPolicy(double Width, double Height, double Scale)
{
    /// <summary>
    /// One view at a time (Effects, Editor or Routing), chosen with a segmented
    /// control; input, output and presets move to the Routing view.
    /// </summary>
    public bool Tabs => Width < 780;
    /// <summary>Transport moves below the meters.</summary>
    public bool WrapFooter => Width < 700;
    /// <summary>Transport buttons show only their icons.</summary>
    public bool CompactTransport => Width < 700;
    /// <summary>Stream details fit between the meters and the transport.</summary>
    public bool ShowMetadata => Width >= 1040 && Height >= 500;
    public bool ShowCounters => Height >= 460;
    public bool ExpandedEditor => Width >= 1180 && Height >= 650;
    /// <summary>A window or the space for one, in physical pixels.</summary>
    public readonly record struct Bounds(int X, int Y, int Width, int Height)
    {
        public int Right => X + Width;
        public int Bottom => Y + Height;
    }

    /// <summary>
    /// Enlarges a window by up to <paramref name="width"/> and <paramref name="height"/>
    /// without leaving <paramref name="area"/>. It moves only as far as it must.
    /// A window may hang over an edge, as the invisible borders of one against
    /// it do. One whose centre is elsewhere keeps its position.
    /// </summary>
    public static Bounds Grow(Bounds window, int width, int height, Bounds area)
    {
        var (centreX, centreY) = (window.X + window.Width / 2, window.Y + window.Height / 2);
        var here = centreX >= area.X && centreX < area.Right && centreY >= area.Y && centreY < area.Bottom;
        var grown = window with
        {
            Width = Math.Max(window.Width, Math.Min(window.Width + Math.Max(0, width), area.Width)),
            Height = Math.Max(window.Height, Math.Min(window.Height + Math.Max(0, height), area.Height)),
        };
        return here
            ? grown with
            {
                X = Math.Min(grown.X, Math.Max(area.X, area.Right - grown.Width)),
                Y = Math.Min(grown.Y, Math.Max(area.Y, area.Bottom - grown.Height)),
            }
            : grown;
    }

    public static LayoutPolicy FromViewport(double width, double height, int scale) =>
        new(width / Factor(scale), height / Factor(scale), Factor(scale));
    private static double Factor(int scale) => scale is 125 or 150 ? scale / 100.0 : 1.0;
}
