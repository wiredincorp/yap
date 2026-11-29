namespace MicChain.App;

/// <summary>Policy consumes effective XAML pixels, after Windows DPI scaling.</summary>
public sealed record LayoutPolicy(double Width, double Height, double Scale)
{
    /// <summary>Input and output sit in the title bar beside the name and presets.</summary>
    public bool InlineRouting => Width >= 980;
    /// <summary>
    /// One view at a time (Effects, Editor or Routing), chosen with a segmented
    /// control; routing and presets move to the Routing view.
    /// </summary>
    public bool Tabs => Width < 780;
    /// <summary>Input and output stack, one above the other.</summary>
    public bool StackRouting => Tabs;
    /// <summary>Transport moves below the meters.</summary>
    public bool WrapFooter => Width < 700;
    /// <summary>Transport buttons show only their icons.</summary>
    public bool CompactTransport => Width < 700;
    /// <summary>Stream details fit between the meters and the transport.</summary>
    public bool ShowMetadata => Width >= 1040 && Height >= 500;
    public bool ShowCounters => Height >= 460;
    public bool ExpandedEditor => Width >= 1180 && Height >= 650;
    public static LayoutPolicy FromViewport(double width, double height, int scale) =>
        new(width / Factor(scale), height / Factor(scale), Factor(scale));
    private static double Factor(int scale) => scale is 125 or 150 ? scale / 100.0 : 1.0;
}
