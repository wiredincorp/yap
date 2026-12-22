using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Automation.Provider;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Markup;
using Microsoft.UI.Xaml.Media;
using Windows.Foundation;
using Windows.System;
using Windows.UI.Core;
using Ellipse = Microsoft.UI.Xaml.Shapes.Ellipse;
using Line = Microsoft.UI.Xaml.Shapes.Line;
using Path = Microsoft.UI.Xaml.Shapes.Path;

namespace MicChain.App;

/// <summary>
/// Compact open-bottom amount dial (0 to 100% wet) for a chain row.
/// Supports vertical drag, Shift fine drag, Ctrl/double-click reset, and keyboard/UIA control.
/// The row owns wheel input and the chain draft.
/// </summary>
internal sealed partial class SidebarAmountKnob : UserControl
{
    private const string Help = "Drag up or down, or use the arrow keys. Hold Shift for fine control. Double-click or press End to reset.";
    private static readonly InputSystemCursor Cursor = InputSystemCursor.Create(InputSystemCursorShape.SizeNorthSouth);
    private readonly Action<float> _change;
    private readonly Action<bool>? _draggingChanged;
    private readonly ArcSegment _arc = new() { Size = new(12, 12), SweepDirection = SweepDirection.Clockwise };
    private readonly Path _fill;
    private readonly Ellipse _cap;
    private readonly Line _notch;
    private float _value = -1;
    private Pointer? _pointer;
    private double _dragAmount, _lastY;
    private bool _hovered;

    public SidebarAmountKnob(Action<float> change, Action<bool>? draggingChanged = null)
    {
        _change = change;
        _draggingChanged = draggingChanged;
        IsTabStop = true;
        UseSystemFocusVisuals = true;
        Width = Height = 34;
        VerticalAlignment = VerticalAlignment.Center;
        ProtectedCursor = Cursor;
        ManipulationMode = ManipulationModes.None;
        AutomationProperties.SetHelpText(this, Help);
        AutomationProperties.SetAutomationId(this, "EffectAmount");

        // Open-bottom 270 degree arc from 7:30 clockwise to 4:30.
        // ThemeResource brushes keep dark, light and high contrast in sync.
        var dial = (Canvas)XamlReader.Load("""
            <Canvas xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                    Width="34" Height="34" Background="Transparent">
                <Path Stroke="{ThemeResource TextFillColorSecondaryBrush}" Opacity="0.38"
                      StrokeThickness="2.6" StrokeStartLineCap="Round" StrokeEndLineCap="Round"
                      Data="M 8.515,25.485 A 12,12 0 1 1 25.485,25.485"/>
                <Path Stroke="{ThemeResource EffectIconBrush}" StrokeThickness="2.6"
                      StrokeStartLineCap="Round" StrokeEndLineCap="Round"/>
                <Ellipse Canvas.Left="8.5" Canvas.Top="8.5" Width="17" Height="17"
                         Fill="{ThemeResource TextFillColorPrimaryBrush}" Opacity="0.13"/>
                <Line Stroke="{ThemeResource TextFillColorPrimaryBrush}" StrokeThickness="2"
                      StrokeStartLineCap="Round" StrokeEndLineCap="Round"/>
            </Canvas>
            """);
        _fill = (Path)dial.Children[1];
        _cap = (Ellipse)dial.Children[2];
        _notch = (Line)dial.Children[3];
        _fill.Data = new PathGeometry { Figures = { new PathFigure { StartPoint = new(8.515, 25.485), Segments = { _arc } } } };
        Content = dial;

        PointerEntered += (_, _) => { _hovered = true; UpdateCap(); };
        PointerExited += (_, _) => { _hovered = false; UpdateCap(); };
        PointerPressed += Press;
        PointerMoved += Drag;
        PointerReleased += EndDrag;
        PointerCanceled += EndDrag;
        PointerCaptureLost += (_, e) =>
        {
            if (_pointer?.PointerId != e.Pointer.PointerId) { return; }
            _pointer = null;
            UpdateCap();
            _draggingChanged?.Invoke(false);
        };
        DoubleTapped += (_, e) =>
        {
            if (_pointer is { } pointer)
            {
                _pointer = null;
                ReleasePointerCapture(pointer);
                UpdateCap();
                _draggingChanged?.Invoke(false);
            }
            _change(100);
            e.Handled = true;
        };
        Tapped += (_, e) => e.Handled = true;
        PreviewKeyDown += OnDialKey;
    }

    public static SidebarAmountKnob CreatePreview(float mix, bool enabled)
    {
        var preview = new SidebarAmountKnob(_ => { })
        {
            IsHitTestVisible = false,
            IsTabStop = false,
        };
        AutomationProperties.SetAccessibilityView(preview, AccessibilityView.Raw);
        preview.Show(mix, enabled);
        return preview;
    }

    public void Show(float mix, bool enabled)
    {
        Opacity = enabled ? 1 : 0.55;
        mix = Math.Clamp(mix, 0, 100);
        if (Math.Abs(_value - mix) < 1e-4f) { return; }
        var previous = _value;
        _value = mix;
        var radians = (135 + 2.7 * mix) * Math.PI / 180;
        var (y, x) = Math.SinCos(radians);
        _arc.IsLargeArc = mix > 100 * 2.0 / 3;
        _arc.Point = new Point(17 + 12 * x, 17 + 12 * y);
        _fill.Visibility = mix > 0.5f ? Visibility.Visible : Visibility.Collapsed;
        _notch.X1 = 17 + 2.8 * x;
        _notch.Y1 = 17 + 2.8 * y;
        _notch.X2 = 17 + 7.5 * x;
        _notch.Y2 = 17 + 7.5 * y;
        ToolTipService.SetToolTip(this, $"Amount {mix:0}% wet\n{Help}");
        if (previous >= 0 && FrameworkElementAutomationPeer.FromElement(this) is { } peer)
        {
            peer.RaisePropertyChangedEvent(RangeValuePatternIdentifiers.ValueProperty, (double)previous, (double)mix);
        }
    }

    private void UpdateCap() => _cap.Opacity = _pointer is not null ? 0.24 : _hovered ? 0.19 : 0.13;

    private void Press(object sender, PointerRoutedEventArgs e)
    {
        var point = e.GetCurrentPoint(this);
        if (_pointer is not null || !point.Properties.IsLeftButtonPressed) { return; }
        e.Handled = true;
        Focus(FocusState.Pointer);
        if (e.KeyModifiers.HasFlag(VirtualKeyModifiers.Control)) { _change(100); return; }
        if (!CapturePointer(e.Pointer)) { return; }
        _pointer = e.Pointer;
        _dragAmount = _value < 0 ? 100 : _value;
        _lastY = point.Position.Y;
        UpdateCap();
        _draggingChanged?.Invoke(true);
    }

    private void Drag(object sender, PointerRoutedEventArgs e)
    {
        if (e.Pointer.PointerId != _pointer?.PointerId) { return; }
        e.Handled = true;
        var y = e.GetCurrentPoint(this).Position.Y;
        _dragAmount = EffectAmount.Drag(_dragAmount, _lastY - y, e.KeyModifiers.HasFlag(VirtualKeyModifiers.Shift));
        _lastY = y;
        var mix = (float)Math.Round(_dragAmount);
        if (Math.Abs(mix - _value) > 1e-3f) { _change(mix); }
    }

    private void EndDrag(object sender, PointerRoutedEventArgs e)
    {
        if (e.Pointer.PointerId != _pointer?.PointerId) { return; }
        _pointer = null;
        ReleasePointerCapture(e.Pointer);
        UpdateCap();
        _draggingChanged?.Invoke(false);
        e.Handled = true;
    }

    private void OnDialKey(object sender, KeyRoutedEventArgs e)
    {
        var fine = (InputKeyboardSource.GetKeyStateForCurrentThread(VirtualKey.Shift) & CoreVirtualKeyStates.Down) != 0;
        var current = _value < 0 ? 100 : _value;
        switch (e.Key)
        {
            case VirtualKey.Home: _change(0); break;
            case VirtualKey.End: _change(100); break;
            case VirtualKey.PageUp: _change(Math.Clamp(current + (fine ? 5 : 25), 0, 100)); break;
            case VirtualKey.PageDown: _change(Math.Clamp(current - (fine ? 5 : 25), 0, 100)); break;
            case VirtualKey.Up or VirtualKey.Right or VirtualKey.Add or (VirtualKey)187:
                _change(EffectAmount.Next(current, 1, fine)); break;
            case VirtualKey.Down or VirtualKey.Left or VirtualKey.Subtract or (VirtualKey)189:
                _change(EffectAmount.Next(current, -1, fine)); break;
            default: return;
        }
        e.Handled = true;
    }

    protected override AutomationPeer OnCreateAutomationPeer() => new Peer(this);

    private sealed partial class Peer(SidebarAmountKnob owner) : FrameworkElementAutomationPeer(owner), IRangeValueProvider
    {
        protected override AutomationControlType GetAutomationControlTypeCore() => AutomationControlType.Slider;
        protected override string GetClassNameCore() => nameof(SidebarAmountKnob);
        protected override bool IsControlElementCore() => true;
        protected override object? GetPatternCore(PatternInterface patternInterface) =>
            patternInterface == PatternInterface.RangeValue ? this : base.GetPatternCore(patternInterface);
        public bool IsReadOnly => !owner.IsEnabled;
        public double LargeChange => EffectAmount.CoarseStep;
        public double SmallChange => EffectAmount.FineStep;
        public double Minimum => 0;
        public double Maximum => 100;
        public double Value => owner._value < 0 ? 100 : owner._value;

        public void SetValue(double value)
        {
            if (!IsReadOnly && double.IsFinite(value)) { owner._change((float)Math.Clamp(value, Minimum, Maximum)); }
        }
    }
}
