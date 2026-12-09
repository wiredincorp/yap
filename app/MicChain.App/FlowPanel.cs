using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Windows.Foundation;

namespace MicChain.App;

/// <summary>
/// Lays its children out left to right and starts a new line when the next one
/// would not fit, so a row of buttons stays whole in a narrow window instead of
/// being cut off at the edge.
/// </summary>
public sealed class FlowPanel : Panel
{
    public double Spacing { get; set; } = 8;
    public double LineSpacing { get; set; } = 8;

    protected override Size MeasureOverride(Size availableSize)
    {
        var (x, y, line, widest) = (0.0, 0.0, 0.0, 0.0);
        foreach (var child in Children)
        {
            child.Measure(new Size(availableSize.Width, double.PositiveInfinity));
            var size = child.DesiredSize;
            if (size.Width == 0 && size.Height == 0) { continue; }
            if (x > 0 && x + size.Width > availableSize.Width) { y += line + LineSpacing; x = line = 0; }
            x += size.Width + Spacing;
            line = Math.Max(line, size.Height);
            widest = Math.Max(widest, x - Spacing);
        }
        return new Size(double.IsInfinity(availableSize.Width) ? widest : Math.Min(widest, availableSize.Width), y + line);
    }

    protected override Size ArrangeOverride(Size finalSize)
    {
        var (x, y, line) = (0.0, 0.0, 0.0);
        foreach (var child in Children)
        {
            var size = child.DesiredSize;
            if (size.Width == 0 && size.Height == 0) { child.Arrange(new Rect(0, 0, 0, 0)); continue; }
            if (x > 0 && x + size.Width > finalSize.Width) { y += line + LineSpacing; x = line = 0; }
            child.Arrange(new Rect(x, y, Math.Min(size.Width, finalSize.Width), size.Height));
            x += size.Width + Spacing;
            line = Math.Max(line, size.Height);
        }
        return finalSize;
    }
}
