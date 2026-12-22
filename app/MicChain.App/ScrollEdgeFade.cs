using System.Numerics;
using Microsoft.UI.Composition;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Hosting;
using Microsoft.UI.Xaml.Media;
using Windows.UI;

namespace MicChain.App;

/// <summary>
/// Attached alpha edge fade masks for <see cref="ScrollViewer"/>.
/// Masks the scrolling content directly on the composition layer so Mica, Acrylic,
/// and translucent cards show cleanly through faded edges without opaque overlays,
/// leaving scrollbars, hit testing, focus visuals, and automation untouched.
/// </summary>
public static class ScrollEdgeFade
{
    public static readonly DependencyProperty IsEnabledProperty = DependencyProperty.RegisterAttached(
        "IsEnabled",
        typeof(bool),
        typeof(ScrollEdgeFade),
        new PropertyMetadata(false, OnIsEnabledChanged));

    public static readonly DependencyProperty FadeLengthProperty = DependencyProperty.RegisterAttached(
        "FadeLength",
        typeof(double),
        typeof(ScrollEdgeFade),
        new PropertyMetadata(ScrollEdgeFadeMath.DefaultFadeLength, OnFadeLengthChanged));

    private static readonly DependencyProperty ControllerProperty = DependencyProperty.RegisterAttached(
        "Controller",
        typeof(FadeController),
        typeof(ScrollEdgeFade),
        new PropertyMetadata(null));

    public static bool GetIsEnabled(DependencyObject obj) => (bool)obj.GetValue(IsEnabledProperty);
    public static void SetIsEnabled(DependencyObject obj, bool value) => obj.SetValue(IsEnabledProperty, value);

    public static double GetFadeLength(DependencyObject obj) => (double)obj.GetValue(FadeLengthProperty);
    public static void SetFadeLength(DependencyObject obj, double value) => obj.SetValue(FadeLengthProperty, value);

    private static void OnIsEnabledChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is not ScrollViewer scrollViewer) { return; }
        var enabled = e.NewValue is true;
        var existing = (FadeController?)scrollViewer.GetValue(ControllerProperty);
        if (enabled)
        {
            if (existing is not null || ShouldSkip(scrollViewer)) { return; }
            var controller = new FadeController(scrollViewer);
            scrollViewer.SetValue(ControllerProperty, controller);
            controller.Attach();
        }
        else if (existing is not null)
        {
            existing.Detach();
            scrollViewer.ClearValue(ControllerProperty);
        }
    }

    private static void OnFadeLengthChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is ScrollViewer scrollViewer && scrollViewer.GetValue(ControllerProperty) is FadeController controller)
        {
            controller.Refresh();
        }
    }

    // Do not fade internal scrolling surfaces of text inputs so carets and
    // selection edges stay sharp.
    private static bool ShouldSkip(ScrollViewer scrollViewer)
    {
        if (scrollViewer.Name != "ContentElement") { return false; }
        DependencyObject? current = scrollViewer;
        for (var i = 0; i < 4 && current is not null; i++)
        {
            current = VisualTreeHelper.GetParent(current);
            if (current is TextBox or PasswordBox or RichEditBox) { return true; }
        }
        return false;
    }

    private sealed class FadeController(ScrollViewer scrollViewer)
    {
        private static readonly Color TransparentWhite = Color.FromArgb(0, 255, 255, 255);
        private static readonly Color OpaqueWhite = Color.FromArgb(255, 255, 255, 255);

        private readonly ScrollViewer _scrollViewer = scrollViewer;
        private readonly List<(DependencyProperty Property, long Token)> _propertyTokens = [];
        private ScrollContentPresenter? _presenter;
        private Panel? _parentPanel;
        private Border? _overlayHost;

        private Compositor? _compositor;
        private Visual? _presenterVisual;
        private CompositionVisualSurface? _contentSurface;
        private CompositionSurfaceBrush? _contentBrush;
        private CompositionLinearGradientBrush? _verticalGradient;
        private CompositionLinearGradientBrush? _horizontalGradient;
        private SpriteVisual? _verticalMaskSprite;
        private CompositionVisualSurface? _verticalMaskSurface;
        private CompositionSurfaceBrush? _verticalMaskBrush;
        private CompositionMaskBrush? _combinedMaskBrush;
        private SpriteVisual? _maskSprite;
        private CompositionVisualSurface? _maskSurface;
        private CompositionSurfaceBrush? _maskSurfaceBrush;
        private CompositionMaskBrush? _finalMaskBrush;
        private SpriteVisual? _overlaySprite;

        private bool _attached;
        private bool _maskActive;
        private ScrollEdgeFades _lastFades;
        private double _lastWidth = -1;
        private double _lastHeight = -1;

        public void Attach()
        {
            if (_attached) { return; }
            _attached = true;
            _scrollViewer.Loaded += OnLoaded;
            _scrollViewer.Unloaded += OnUnloaded;
            _scrollViewer.ViewChanged += OnViewChanged;
            _scrollViewer.SizeChanged += OnSizeChanged;
            Watch(ScrollViewer.ScrollableHeightProperty);
            Watch(ScrollViewer.ScrollableWidthProperty);
            Watch(ScrollViewer.ViewportHeightProperty);
            Watch(ScrollViewer.ViewportWidthProperty);
            Watch(ScrollViewer.VerticalScrollModeProperty);
            Watch(ScrollViewer.HorizontalScrollModeProperty);
            Watch(ScrollViewer.VerticalScrollBarVisibilityProperty);
            Watch(ScrollViewer.HorizontalScrollBarVisibilityProperty);
            Watch(Control.PaddingProperty);
            if (_scrollViewer.IsLoaded)
            {
                EnsureVisualHost();
                Refresh();
            }
        }

        public void Detach()
        {
            if (!_attached) { return; }
            _attached = false;
            _scrollViewer.Loaded -= OnLoaded;
            _scrollViewer.Unloaded -= OnUnloaded;
            _scrollViewer.ViewChanged -= OnViewChanged;
            _scrollViewer.SizeChanged -= OnSizeChanged;
            foreach (var (property, token) in _propertyTokens)
            {
                _scrollViewer.UnregisterPropertyChangedCallback(property, token);
            }
            _propertyTokens.Clear();
            ReleaseVisualHost(removeHost: true);
        }

        public void Refresh()
        {
            if (!_attached || !_scrollViewer.IsLoaded) { return; }
            if (ShouldSkip(_scrollViewer))
            {
                ReleaseVisualHost(removeHost: true);
                return;
            }
            if (_presenter is null && !EnsureVisualHost()) { return; }
            Update();
        }

        private void Watch(DependencyProperty property)
        {
            var token = _scrollViewer.RegisterPropertyChangedCallback(property, OnScrollPropertyChanged);
            _propertyTokens.Add((property, token));
        }

        private void OnScrollPropertyChanged(DependencyObject sender, DependencyProperty dp) => Refresh();
        private void OnLoaded(object sender, RoutedEventArgs e) => Refresh();
        private void OnViewChanged(object? sender, ScrollViewerViewChangedEventArgs e) => Refresh();
        private void OnSizeChanged(object sender, SizeChangedEventArgs e) => Refresh();
        private void OnPresenterSizeChanged(object sender, SizeChangedEventArgs e) => Refresh();

        private void OnUnloaded(object sender, RoutedEventArgs e)
        {
            // Release GPU surfaces while detached from the tree; OnLoaded rebuilds them.
            DeactivateMask();
            DisposeComposition();
        }

        private bool EnsureVisualHost()
        {
            if (_presenter is not null && _overlayHost is not null) { return true; }
            var presenter = FindPresenter(_scrollViewer);
            if (presenter is null)
            {
                _scrollViewer.ApplyTemplate();
                presenter = FindPresenter(_scrollViewer);
            }
            if (presenter is null || VisualTreeHelper.GetParent(presenter) is not Panel parentPanel) { return false; }

            var host = new Border
            {
                IsHitTestVisible = false,
                Background = null,
                Margin = presenter.Margin,
            };
            AutomationProperties.SetAccessibilityView(host, AccessibilityView.Raw);
            Grid.SetRow(host, Grid.GetRow(presenter));
            Grid.SetColumn(host, Grid.GetColumn(presenter));
            Grid.SetRowSpan(host, Grid.GetRowSpan(presenter));
            Grid.SetColumnSpan(host, Grid.GetColumnSpan(presenter));

            var index = parentPanel.Children.IndexOf(presenter);
            if (index < 0) { return false; }
            // Place immediately after ScrollContentPresenter and below the ScrollBars.
            parentPanel.Children.Insert(index + 1, host);

            _presenter = presenter;
            _parentPanel = parentPanel;
            _overlayHost = host;
            _presenter.SizeChanged += OnPresenterSizeChanged;
            return true;
        }

        private void ReleaseVisualHost(bool removeHost)
        {
            DeactivateMask();
            DisposeComposition();
            if (_presenter is not null)
            {
                _presenter.SizeChanged -= OnPresenterSizeChanged;
                _presenter = null;
            }
            if (removeHost && _parentPanel is not null && _overlayHost is not null)
            {
                _parentPanel.Children.Remove(_overlayHost);
                _overlayHost = null;
                _parentPanel = null;
            }
        }

        private void Update()
        {
            if (_presenter is null || _overlayHost is null) { return; }
            _overlayHost.Margin = _presenter.Margin;

            var width = _presenter.ActualWidth;
            var height = _presenter.ActualHeight;
            var allowVertical = _scrollViewer.VerticalScrollMode != ScrollMode.Disabled
                && _scrollViewer.VerticalScrollBarVisibility != ScrollBarVisibility.Disabled;
            var allowHorizontal = _scrollViewer.HorizontalScrollMode != ScrollMode.Disabled
                && _scrollViewer.HorizontalScrollBarVisibility != ScrollBarVisibility.Disabled;

            var fades = ScrollEdgeFadeMath.Compute(
                _scrollViewer.VerticalOffset,
                _scrollViewer.ScrollableHeight,
                height,
                allowVertical,
                _scrollViewer.HorizontalOffset,
                _scrollViewer.ScrollableWidth,
                width,
                allowHorizontal,
                GetFadeLength(_scrollViewer));

            if (!fades.HasAny || width <= 1 || height <= 1)
            {
                if (_maskActive) { DeactivateMask(); }
                _lastFades = default;
                _lastWidth = width;
                _lastHeight = height;
                return;
            }

            if (_maskActive
                && fades == _lastFades
                && Math.Abs(width - _lastWidth) < 0.25
                && Math.Abs(height - _lastHeight) < 0.25)
            {
                return;
            }

            ApplyMask(fades, (float)width, (float)height);
            _lastFades = fades;
            _lastWidth = width;
            _lastHeight = height;
        }

        private void EnsureComposition()
        {
            if (_presenter is null || _overlayHost is null) { return; }
            var visual = ElementCompositionPreview.GetElementVisual(_presenter);
            if (_compositor is not null && ReferenceEquals(_compositor, visual.Compositor) && ReferenceEquals(_presenterVisual, visual))
            {
                return;
            }
            DisposeComposition();
            _presenterVisual = visual;
            _compositor = visual.Compositor;

            _contentSurface = _compositor.CreateVisualSurface();
            _contentBrush = _compositor.CreateSurfaceBrush(_contentSurface);
            _contentBrush.Stretch = CompositionStretch.None;
            _contentBrush.HorizontalAlignmentRatio = 0f;
            _contentBrush.VerticalAlignmentRatio = 0f;
            _contentBrush.SnapToPixels = true;

            _verticalGradient = _compositor.CreateLinearGradientBrush();
            _verticalGradient.MappingMode = CompositionMappingMode.Relative;
            _verticalGradient.StartPoint = new Vector2(0.5f, 0f);
            _verticalGradient.EndPoint = new Vector2(0.5f, 1f);

            _horizontalGradient = _compositor.CreateLinearGradientBrush();
            _horizontalGradient.MappingMode = CompositionMappingMode.Relative;
            _horizontalGradient.StartPoint = new Vector2(0f, 0.5f);
            _horizontalGradient.EndPoint = new Vector2(1f, 0.5f);

            _maskSprite = _compositor.CreateSpriteVisual();
            _maskSurface = _compositor.CreateVisualSurface();
            _maskSurface.SourceVisual = _maskSprite;
            _maskSurfaceBrush = _compositor.CreateSurfaceBrush(_maskSurface);
            _maskSurfaceBrush.Stretch = CompositionStretch.Fill;

            _finalMaskBrush = _compositor.CreateMaskBrush();
            _finalMaskBrush.Source = _contentBrush;
            _finalMaskBrush.Mask = _maskSurfaceBrush;

            _overlaySprite = _compositor.CreateSpriteVisual();
            _overlaySprite.Brush = _finalMaskBrush;
            _overlaySprite.IsVisible = false;
            ElementCompositionPreview.SetElementChildVisual(_overlayHost, _overlaySprite);
        }

        private void ApplyMask(ScrollEdgeFades fades, float width, float height)
        {
            EnsureComposition();
            if (_compositor is null || _presenterVisual is null || _contentSurface is null
                || _verticalGradient is null || _horizontalGradient is null
                || _maskSprite is null || _maskSurface is null || _overlaySprite is null)
            {
                return;
            }

            _contentSurface.SourceVisual = _presenterVisual;
            _contentSurface.SourceOffset = Vector2.Zero;
            _contentSurface.SourceSize = new Vector2(width, height);

            if (fades.HasVertical && fades.HasHorizontal)
            {
                UpdateStops(_verticalGradient, fades.Top, fades.Bottom, height);
                UpdateStops(_horizontalGradient, fades.Left, fades.Right, width);

                _verticalMaskSprite ??= _compositor.CreateSpriteVisual();
                _verticalMaskSprite.Brush = _verticalGradient;
                _verticalMaskSprite.Size = new Vector2(4f, height);

                _verticalMaskSurface ??= _compositor.CreateVisualSurface();
                _verticalMaskSurface.SourceVisual = _verticalMaskSprite;
                _verticalMaskSurface.SourceSize = new Vector2(4f, height);

                if (_verticalMaskBrush is null)
                {
                    _verticalMaskBrush = _compositor.CreateSurfaceBrush(_verticalMaskSurface);
                    _verticalMaskBrush.Stretch = CompositionStretch.Fill;
                }

                _combinedMaskBrush ??= _compositor.CreateMaskBrush();
                _combinedMaskBrush.Source = _horizontalGradient;
                _combinedMaskBrush.Mask = _verticalMaskBrush;

                _maskSprite.Brush = _combinedMaskBrush;
                _maskSprite.Size = new Vector2(width, height);
                _maskSurface.SourceSize = new Vector2(width, height);
            }
            else if (fades.HasVertical)
            {
                UpdateStops(_verticalGradient, fades.Top, fades.Bottom, height);
                _maskSprite.Brush = _verticalGradient;
                _maskSprite.Size = new Vector2(4f, height);
                _maskSurface.SourceSize = new Vector2(4f, height);
            }
            else
            {
                UpdateStops(_horizontalGradient, fades.Left, fades.Right, width);
                _maskSprite.Brush = _horizontalGradient;
                _maskSprite.Size = new Vector2(width, 4f);
                _maskSurface.SourceSize = new Vector2(width, 4f);
            }

            _overlaySprite.Offset = Vector3.Zero;
            _overlaySprite.Size = new Vector2(width, height);
            _overlaySprite.IsVisible = true;
            // CompositionVisualSurface ignores SourceVisual's own Opacity, so hiding
            // the presenter visual prevents double-drawing while keeping XAML hit testing intact.
            _presenterVisual.Opacity = 0f;
            _maskActive = true;
        }

        private void DeactivateMask()
        {
            if (_presenterVisual is not null) { _presenterVisual.Opacity = 1f; }
            if (_overlaySprite is not null) { _overlaySprite.IsVisible = false; }
            if (_contentSurface is not null) { _contentSurface.SourceVisual = null; }
            _maskActive = false;
            _lastFades = default;
        }

        private void DisposeComposition()
        {
            if (_overlayHost is not null) { ElementCompositionPreview.SetElementChildVisual(_overlayHost, null); }
            _overlaySprite?.Dispose(); _overlaySprite = null;
            _finalMaskBrush?.Dispose(); _finalMaskBrush = null;
            _maskSurfaceBrush?.Dispose(); _maskSurfaceBrush = null;
            _maskSurface?.Dispose(); _maskSurface = null;
            _maskSprite?.Dispose(); _maskSprite = null;
            _combinedMaskBrush?.Dispose(); _combinedMaskBrush = null;
            _verticalMaskBrush?.Dispose(); _verticalMaskBrush = null;
            _verticalMaskSurface?.Dispose(); _verticalMaskSurface = null;
            _verticalMaskSprite?.Dispose(); _verticalMaskSprite = null;
            _horizontalGradient?.Dispose(); _horizontalGradient = null;
            _verticalGradient?.Dispose(); _verticalGradient = null;
            _contentBrush?.Dispose(); _contentBrush = null;
            _contentSurface?.Dispose(); _contentSurface = null;
            _presenterVisual = null;
            _compositor = null;
            _maskActive = false;
            _lastFades = default;
            _lastWidth = -1;
            _lastHeight = -1;
        }

        private static void UpdateStops(CompositionLinearGradientBrush brush, float startFade, float endFade, float extent)
        {
            var stops = brush.ColorStops;
            stops.Clear();
            var compositor = brush.Compositor;
            if (startFade > 0f)
            {
                stops.Add(compositor.CreateColorGradientStop(0f, TransparentWhite));
                stops.Add(compositor.CreateColorGradientStop(Math.Clamp(startFade / extent, 0f, 1f), OpaqueWhite));
            }
            else
            {
                stops.Add(compositor.CreateColorGradientStop(0f, OpaqueWhite));
            }

            if (endFade > 0f)
            {
                stops.Add(compositor.CreateColorGradientStop(Math.Clamp(1f - endFade / extent, 0f, 1f), OpaqueWhite));
                stops.Add(compositor.CreateColorGradientStop(1f, TransparentWhite));
            }
            else
            {
                stops.Add(compositor.CreateColorGradientStop(1f, OpaqueWhite));
            }
        }

        private static ScrollContentPresenter? FindPresenter(DependencyObject root)
        {
            var count = VisualTreeHelper.GetChildrenCount(root);
            for (var i = 0; i < count; i++)
            {
                var child = VisualTreeHelper.GetChild(root, i);
                if (child is ScrollContentPresenter presenter) { return presenter; }
                // Never descend into nested ScrollViewers.
                if (child is ScrollViewer) { continue; }
                if (FindPresenter(child) is { } nested) { return nested; }
            }
            return null;
        }
    }
}
