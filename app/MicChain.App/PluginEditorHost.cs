using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.Foundation;

namespace MicChain.App;

/// <summary>
/// Shows a plugin's own editor inside yap. The editor is a window that belongs
/// to the audio engine process; this element reserves its space, scrolls it,
/// and keeps the engine told where to draw it and which part is visible.
/// XAML cannot draw over a native child window, so the editor is hidden while
/// a popup could overlap it (see <see cref="Suspended"/>).
/// </summary>
public sealed class PluginEditorHost : UserControl
{
    private readonly PluginRef _plugin;
    private readonly IPluginBridge _bridge;
    private readonly ScrollViewer _scroll = new()
    {
        HorizontalScrollBarVisibility = ScrollBarVisibility.Auto, VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
        HorizontalScrollMode = ScrollMode.Auto, VerticalScrollMode = ScrollMode.Auto, ZoomMode = ZoomMode.Disabled,
    };
    // Centred across the pane when the editor is narrower than it (fixed-size
    // plugins in a wide window); Origin() follows wherever layout puts it.
    private readonly Border _space = new() { HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Top };
    private readonly TextBlock _status = TextStyles.Text("", TextStyles.SecondaryBody, wrap: true);
    private PluginEditorSize? _size;
    private bool _embedding, _placing, _placeAgain, _suspended, _closed;
    private (int X, int Y, int Cx, int Cy, int Cw, int Ch, bool Visible)? _lastPlacement;

    /// <summary>Embedding failed; the caller can offer yap's own controls instead.</summary>
    public event EventHandler<string>? Failed;

    public PluginEditorHost(PluginRef plugin, IPluginBridge bridge)
    {
        _plugin = plugin;
        _bridge = bridge;
        AutomationProperties.SetName(this, $"{plugin.Name} editor");
        _scroll.Content = _space;
        var root = new Grid();
        root.Children.Add(_scroll);
        root.Children.Add(_status);
        Content = root;
        _status.Text = $"Opening {plugin.Name}…";
        Loaded += async (_, _) => await EmbedAsync();
        Unloaded += async (_, _) => await CloseAsync();
        LayoutUpdated += (_, _) => SchedulePlace();
        _scroll.ViewChanged += (_, _) => SchedulePlace();
        _scroll.SizeChanged += (_, _) => { UpdateGutter(); ScheduleFit(); };
    }

    public string Id => _plugin.Id;

    /// <summary>Hides the editor while something (a menu, Settings) covers its space.</summary>
    public bool Suspended
    {
        get => _suspended;
        set { if (_suspended != value) { _suspended = value; SchedulePlace(); } }
    }

    /// <summary>The plugin resized its editor.</summary>
    public void Resize(int width, int height)
    {
        _size = (_size ?? new PluginEditorSize(width, height)) with { Width = width, Height = height };
        ApplySize();
    }

    private double PixelsPerDip
    {
        get
        {
            // Includes yap's own interface scale, which is a render transform.
            var probe = TransformToVisual(null).TransformBounds(new Rect(0, 0, 100, 100));
            return probe.Width / 100 * (XamlRoot?.RasterizationScale ?? 1);
        }
    }

    private void ApplySize()
    {
        if (_size is not { } size || XamlRoot is null) { return; }
        var scale = PixelsPerDip;
        _space.Width = size.Width / scale;
        _space.Height = size.Height / scale;
        UpdateGutter();
        SchedulePlace();
    }

    private async Task EmbedAsync()
    {
        if (_embedding || _closed || XamlRoot is null) { return; }
        _embedding = true;
        try
        {
            var (x, y) = Origin();
            _size = await _bridge.EmbedEditorAsync(_plugin.Id, x, y);
            if (_closed) { await _bridge.CloseEmbeddedEditorAsync(_plugin.Id); return; }
            _status.Visibility = Visibility.Collapsed;
            ApplySize();
            await PlaceAsync();
            ScheduleFit();
        }
        catch (Exception error) when (error is EngineException or IOException)
        {
            _status.Text = error.Message;
            Failed?.Invoke(this, error.Message);
        }
        finally { _embedding = false; }
    }

    private bool _fitting, _fitAgain;

    /// <summary>Plugins that can resize fill the pane instead of keeping their default size.</summary>
    private void ScheduleFit()
    {
        if (_size is not { Resizable: true } || _closed) { return; }
        if (_fitting) { _fitAgain = true; return; }
        _ = FitAsync();
    }

    private async Task FitAsync()
    {
        _fitting = true;
        try
        {
            do
            {
                _fitAgain = false;
                if (_size is not { Resizable: true } size || XamlRoot is null || _scroll.ViewportWidth <= 0) { return; }
                var scale = PixelsPerDip;
                var width = (int)Math.Floor(_scroll.ViewportWidth * scale);
                var height = (int)Math.Floor(_scroll.ViewportHeight * scale);
                if (Math.Abs(width - size.Width) < 4 && Math.Abs(height - size.Height) < 4) { continue; }
                _size = await _bridge.ResizeEditorAsync(_plugin.Id, width, height);
                ApplySize();
            }
            while (_fitAgain && !_closed);
        }
        catch (Exception error) when (error is EngineException or IOException) { }
        finally { _fitting = false; }
    }

    private async Task CloseAsync()
    {
        _closed = true;
        if (_size is null) { return; }
        try { await _bridge.CloseEmbeddedEditorAsync(_plugin.Id); }
        catch (Exception error) when (error is EngineException or IOException) { }
    }

    private (int X, int Y) Origin()
    {
        var scale = XamlRoot?.RasterizationScale ?? 1;
        var point = _space.TransformToVisual(null).TransformPoint(new Point(0, 0));
        return ((int)Math.Round(point.X * scale), (int)Math.Round(point.Y * scale));
    }

    /// <summary>Width kept clear for a scroll bar, which XAML draws over the content it scrolls.</summary>
    private const double ScrollBarGutter = 16;

    /// <summary>
    /// The part of the viewport the editor may cover. The editor window draws
    /// above XAML, so when it overflows an axis the strip where that axis's
    /// scroll bar sits is left uncovered; otherwise the bar is hidden and the
    /// clipped editor gives no sign that the rest of it can be scrolled to.
    /// </summary>
    private Rect VisibleArea()
    {
        var width = _scroll.ViewportWidth;
        var height = _scroll.ViewportHeight;
        if (_scroll.ExtentHeight > height + 0.5) { width = Math.Max(0, width - ScrollBarGutter); }
        if (_scroll.ExtentWidth > width + 0.5) { height = Math.Max(0, height - ScrollBarGutter); }
        return new Rect(0, 0, width, height);
    }

    /// <summary>Pads the scrolled content so its last pixels can scroll clear of the gutter.</summary>
    private void UpdateGutter()
    {
        if (double.IsNaN(_space.Width) || _scroll.ViewportWidth <= 0) { return; }
        var overflowY = _space.Height > _scroll.ViewportHeight + 0.5;
        var overflowX = _space.Width > _scroll.ViewportWidth - (overflowY ? ScrollBarGutter : 0) + 0.5;
        var margin = new Thickness(0, 0, overflowY ? ScrollBarGutter : 0, overflowX ? ScrollBarGutter : 0);
        if (_space.Margin != margin) { _space.Margin = margin; }
    }

    private void SchedulePlace()
    {
        if (_size is null || _closed) { return; }
        if (_placing) { _placeAgain = true; return; }
        _ = PlaceAsync();
    }

    private async Task PlaceAsync()
    {
        if (_size is null || _closed || XamlRoot is null) { return; }
        _placing = true;
        try
        {
            do
            {
                _placeAgain = false;
                var scale = XamlRoot.RasterizationScale;
                var (x, y) = Origin();
                var view = _scroll.TransformToVisual(null).TransformBounds(VisibleArea());
                var placement = (x, y,
                    (int)Math.Floor(view.X * scale), (int)Math.Floor(view.Y * scale),
                    (int)Math.Ceiling(view.Width * scale), (int)Math.Ceiling(view.Height * scale),
                    !_suspended && IsLoaded && Visibility == Visibility.Visible && _scroll.ViewportWidth > 0);
                if (placement == _lastPlacement) { continue; }
                _lastPlacement = placement;
                await _bridge.PlaceEditorAsync(_plugin.Id, placement.x, placement.y,
                    new Rect(placement.Item3, placement.Item4, placement.Item5, placement.Item6), placement.Item7);
            }
            while (_placeAgain && !_closed);
        }
        catch (Exception error) when (error is EngineException or IOException) { }
        finally { _placing = false; }
    }
}
