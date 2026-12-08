using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Windows.Foundation;

namespace MicChain.App;

/// <summary>
/// The window's content: always exactly the window's size, it lays its one
/// child out at that size divided by <see cref="ContentScale"/> and draws it scaled
/// back up (the interface scale preference). Doing this in the layout pass
/// itself keeps the content in step with every frame of a live resize; sizing
/// the child from a window-size event instead could leave it a frame behind,
/// with an unpainted strip along the growing edge.
/// </summary>
public sealed class ScaleHost : Panel
{
    private readonly ScaleTransform _transform = new();
    private double _scale = 1;

    public double ContentScale
    {
        get => _scale;
        set
        {
            if (value <= 0 || value == _scale) { return; }
            _scale = value;
            InvalidateMeasure();
        }
    }

    /// <summary>The child's layout size: the window's size in unscaled pixels.</summary>
    public Size LogicalSize { get; private set; }

    protected override Size MeasureOverride(Size availableSize)
    {
        var inner = new Size(availableSize.Width / _scale, availableSize.Height / _scale);
        foreach (var child in Children) { child.Measure(inner); }
        return new Size(double.IsInfinity(availableSize.Width) ? 0 : availableSize.Width,
            double.IsInfinity(availableSize.Height) ? 0 : availableSize.Height);
    }

    protected override Size ArrangeOverride(Size finalSize)
    {
        LogicalSize = new Size(finalSize.Width / _scale, finalSize.Height / _scale);
        _transform.ScaleX = _transform.ScaleY = _scale;
        foreach (var child in Children)
        {
            var transform = _scale == 1 ? null : _transform;
            if (!ReferenceEquals(child.RenderTransform, transform)) { child.RenderTransform = transform; }
            child.Arrange(new Rect(new Point(0, 0), LogicalSize));
        }
        return finalSize;
    }
}
