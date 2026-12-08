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
/// The engine fits every editor to the space here, never past its own size. One
/// that still does not fit asks for more room once, and until it has it, can be
/// scrolled or popped out from the note above it.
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
    private readonly TextBlock _noteText = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly Grid _note = new() { ColumnSpacing = 12, Padding = new(0, 0, 0, 8), Visibility = Visibility.Collapsed };
    private PluginEditorSize? _size;
    private (int Width, int Height)? _fittedTo;
    private bool _askedForRoom;
    private bool _embedding, _placing, _placeAgain, _suspended, _closed;
    private XamlRoot? _subscribedRoot;
    private (int X, int Y, int Cx, int Cy, int Cw, int Ch, bool Visible)? _lastPlacement;

    /// <summary>Embedding failed; the caller can offer yap's own controls instead.</summary>
    public event EventHandler<string>? Failed;

    /// <summary>
    /// The editor does not fit even at its smallest. Carries the physical pixels
    /// missing to show it at its own size. Raised once per editor, so a window
    /// the user makes smaller afterwards stays that way.
    /// </summary>
    public event EventHandler<(int Width, int Height)>? NeedsRoom;

    /// <summary>The user chose to pop the editor out from the note.</summary>
    public event EventHandler? PopOutRequested;

    public PluginEditorHost(PluginRef plugin, IPluginBridge bridge)
    {
        _plugin = plugin;
        _bridge = bridge;
        AutomationProperties.SetName(this, $"{plugin.Name} editor");
        _scroll.Content = _space;
        _note.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        _note.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        _noteText.Text = $"{plugin.Name} is larger than this space. Scroll to see the rest, enlarge yap, or pop it out.";
        _noteText.VerticalAlignment = VerticalAlignment.Center;
        _note.Children.Add(_noteText);
        var popOut = new Button { Content = "Pop out" };
        AutomationProperties.SetName(popOut, "Pop out to see the whole plugin");
        popOut.Click += (_, _) => PopOutRequested?.Invoke(this, EventArgs.Empty);
        _note.Children.Add(popOut); Grid.SetColumn(popOut, 1);
        var root = new Grid();
        root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        root.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        root.Children.Add(_note);
        root.Children.Add(_scroll); Grid.SetRow(_scroll, 1);
        root.Children.Add(_status); Grid.SetRow(_status, 1);
        Content = root;
        _status.Text = $"Opening {plugin.Name}…";
        Loaded += async (_, _) =>
        {
            AttachXamlRoot();
            await EmbedAsync();
        };
        Unloaded += async (_, _) =>
        {
            DetachXamlRoot();
            await CloseAsync();
        };
        LayoutUpdated += (_, _) => SchedulePlace();
        _scroll.ViewChanged += (_, _) => SchedulePlace();
        _scroll.SizeChanged += (_, _) => UpdateGutter();
        SizeChanged += (_, _) => ScheduleFit();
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
        if (_size is { } size && size.Width == width && size.Height == height) { return; }
        _size = (_size ?? new PluginEditorSize(width, height)) with { Width = width, Height = height };
        ApplySize();
        if (_fittedTo is not { } fitted || width > fitted.Width || height > fitted.Height)
        {
            _fittedTo = null;
            ScheduleFit();
        }
    }

    private void AttachXamlRoot()
    {
        if (XamlRoot is null || ReferenceEquals(_subscribedRoot, XamlRoot)) { return; }
        DetachXamlRoot();
        _subscribedRoot = XamlRoot;
        _subscribedRoot.Changed += OnXamlRootChanged;
    }

    private void DetachXamlRoot()
    {
        if (_subscribedRoot is null) { return; }
        _subscribedRoot.Changed -= OnXamlRootChanged;
        _subscribedRoot = null;
    }

    private void OnXamlRootChanged(XamlRoot sender, XamlRootChangedEventArgs args)
    {
        _fittedTo = null;
        ApplySize();
        ScheduleFit();
        SchedulePlace();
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

    /// <summary>Has the engine fit the editor to the pane, whenever either changed.</summary>
    private void ScheduleFit()
    {
        if (_size is null || _closed) { return; }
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
                if (_size is null || XamlRoot is null || ActualWidth <= 0 || ActualHeight <= 0) { return; }
                var scale = PixelsPerDip;
                // Without the note, whose own height must not decide whether it
                // is needed, or it would appear and disappear in turns.
                var space = ((int)Math.Floor(ActualWidth * scale), (int)Math.Floor(ActualHeight * scale));
                if (space == _fittedTo) { continue; }
                var size = await _bridge.ResizeEditorAsync(_plugin.Id, space.Item1, space.Item2);
                if (_closed) { return; }
                _fittedTo = space;
                _size = size;
                _note.Visibility = size.Fits ? Visibility.Collapsed : Visibility.Visible;
                ApplySize();
                if (size.Fits || _askedForRoom) { continue; }
                _askedForRoom = true;
                var zoom = size.Zoom is > 0 and < 1 ? size.Zoom : 1;
                NeedsRoom?.Invoke(this, (
                    Math.Max(0, (int)Math.Ceiling(size.Width / zoom) - space.Item1),
                    Math.Max(0, (int)Math.Ceiling(size.Height / zoom) - space.Item2)));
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
        _space.VerticalAlignment = _space.Height < _scroll.ViewportHeight ? VerticalAlignment.Center : VerticalAlignment.Top;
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
