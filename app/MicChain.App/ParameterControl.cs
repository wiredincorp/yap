using Microsoft.UI;
using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;
using Windows.Foundation;
using Windows.System;
using Windows.UI;
using PathShape = Microsoft.UI.Xaml.Shapes.Path;

namespace MicChain.App;

internal enum ParameterVisual { Fader, Knob }

/// <summary>
/// Precision audio parameter control supporting both a linear fader and a
/// Teenage Engineering–inspired rotary encoder knob, with bipolar zero-origin
/// arcs/fills, Shift fine-tuning, double-click / Ctrl-click reset to default,
/// and click-to-type inline value entry.
/// </summary>
internal sealed class ParameterControl : UserControl
{
    // Fader geometry.
    private const double TrackHeight = 6, HitHeight = 26, ThumbNormal = 14, ThumbActive = 16;

    // Rotary knob geometry (270° sweep: 135° bottom-left clockwise to 405° bottom-right).
    private const double KnobWidth = 76, KnobHeight = 64, KnobCx = 38, KnobCy = 35;
    private const double ArcRadius = 26.5, CapRadius = 19.5, DishRadius = 15.0;
    private const double SweepStartDeg = 135.0, SweepSpanDeg = 270.0;
    private const int TickCount = 11;

    private static readonly InputSystemCursor HandCursor = InputSystemCursor.Create(InputSystemCursorShape.Hand);
    private static readonly InputSystemCursor VerticalDragCursor = InputSystemCursor.Create(InputSystemCursorShape.SizeNorthSouth);
    private static readonly InputSystemCursor HorizontalDragCursor = InputSystemCursor.Create(InputSystemCursorShape.SizeWestEast);

    private readonly double _min, _max, _step, _defaultValue;
    private readonly bool _logarithmic, _bipolar;
    private readonly ParameterVisual _visual;
    private readonly Color? _roleAccent;
    private readonly Func<double, string> _format;
    private readonly Action<double> _changed;

    private readonly TextBlock _nameText;
    private readonly Button _valueButton;
    private readonly TextBlock _valueText;
    private readonly TextBox _editor;
    private readonly Grid _hitHost;

    // Fader visuals.
    private readonly Canvas? _trackCanvas;
    private readonly Rectangle? _trackBg;
    private readonly Rectangle? _defaultTick;
    private readonly Rectangle? _trackFill;
    private readonly Ellipse? _thumb;

    // Rotary knob visuals.
    private readonly Ellipse? _labelDot;
    private readonly Canvas? _knobCanvas;
    private readonly Line[]? _ticks;
    private readonly Ellipse? _knobDefaultPip;
    private readonly PathShape? _arcBg;
    private readonly PathShape? _arcFill;
    private readonly PathFigure? _arcFillFigure;
    private readonly ArcSegment? _arcFillSegment;
    private readonly Ellipse? _capOuter;
    private readonly Ellipse? _capDish;
    private readonly Line? _pointer;
    private readonly Ellipse? _centerDot;

    // Cached mutable brushes (zero COM SolidColorBrush allocations after construction).
    private readonly SolidColorBrush _accentBrush = new();
    private readonly SolidColorBrush _trackBrush = new();
    private readonly SolidColorBrush _tickMinorBrush = new();
    private readonly SolidColorBrush _tickMajorBrush = new();
    private readonly SolidColorBrush _capFillBrush = new();
    private readonly SolidColorBrush _capStrokeBrush = new();
    private readonly SolidColorBrush _dishFillBrush = new();
    private readonly SolidColorBrush _dishStrokeBrush = new();
    private readonly SolidColorBrush _pointerBrush = new();
    private readonly SolidColorBrush _centerBrush = new();

    private double _value;
    private double _norm;
    private double _dragNorm;
    private double _lastPointerX;
    private double _lastPointerY;
    private long _lastPressTicks;
    private Point _lastPress;
    private bool _dragging, _hovered, _editing, _highContrast, _valueInitialized;
    private Color? _accentOverride;

    public ParameterControl(
        string effectLabel,
        string label,
        double min,
        double max,
        double step,
        double defaultValue,
        bool logarithmic,
        bool bipolar,
        Func<double, string> format,
        Action<double> changed,
        ParameterVisual visual = ParameterVisual.Fader,
        Color? roleAccent = null)
    {
        _min = min;
        _max = max;
        _step = step;
        _defaultValue = Math.Clamp(defaultValue, min, max);
        _logarithmic = logarithmic;
        _bipolar = bipolar;
        _visual = visual;
        _roleAccent = roleAccent;
        _format = format;
        _changed = changed;
        _value = _defaultValue;
        _norm = ToNorm(_value);

        IsTabStop = true;
        UseSystemFocusVisuals = true;
        HorizontalAlignment = HorizontalAlignment.Stretch;
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        AutomationProperties.SetName(this, $"{effectLabel} {label}");
        AutomationProperties.SetHelpText(this, visual == ParameterVisual.Knob
            ? "Drag up or down to turn, hold Shift for fine control, double-click to reset, or click the value to type."
            : "Drag to adjust, hold Shift for fine control, double-click to reset, or click the value to type.");

        _nameText = TextStyles.Text(label, TextStyles.SecondaryCaption);
        _nameText.VerticalAlignment = VerticalAlignment.Center;
        _nameText.TextTrimming = TextTrimming.CharacterEllipsis;
        _nameText.TextWrapping = TextWrapping.NoWrap;

        _valueText = TextStyles.Text(_format(_value), TextStyles.BodyStrong);
        _valueText.FontSize = 12;
        _valueButton = new Button
        {
            Content = _valueText,
            Style = TextStyles.Get("QuietButtonStyle"),
            Padding = new(6, 2, 6, 2),
            MinWidth = 0,
            MinHeight = 22,
            CornerRadius = new(4),
            VerticalAlignment = VerticalAlignment.Center,
            HorizontalAlignment = visual == ParameterVisual.Knob ? HorizontalAlignment.Center : HorizontalAlignment.Right,
        };
        AutomationProperties.SetName(_valueButton, $"Edit {effectLabel} {label} value");
        ToolTipService.SetToolTip(_valueButton, "Click to type an exact value");
        _valueButton.Click += (_, _) => BeginInlineEdit();

        _editor = new TextBox
        {
            MinWidth = 68,
            Width = visual == ParameterVisual.Knob ? 76 : 84,
            MinHeight = 24,
            Height = 24,
            Padding = new(6, 2, 6, 2),
            FontSize = 12,
            TextAlignment = visual == ParameterVisual.Knob ? TextAlignment.Center : TextAlignment.Right,
            VerticalAlignment = VerticalAlignment.Center,
            HorizontalAlignment = visual == ParameterVisual.Knob ? HorizontalAlignment.Center : HorizontalAlignment.Right,
            Visibility = Visibility.Collapsed,
        };
        AutomationProperties.SetName(_editor, $"{effectLabel} {label}");
        _editor.KeyDown += OnEditorKeyDown;
        _editor.LostFocus += (_, _) => CommitInlineEdit();

        var valueSlot = new Grid
        {
            HorizontalAlignment = visual == ParameterVisual.Knob ? HorizontalAlignment.Center : HorizontalAlignment.Right,
        };
        valueSlot.Children.Add(_valueButton);
        valueSlot.Children.Add(_editor);

        if (visual == ParameterVisual.Knob)
        {
            var root = new StackPanel
            {
                Spacing = 2,
                HorizontalAlignment = HorizontalAlignment.Stretch,
            };

            // Label row with Teenage Engineering–style color-coded encoder pip.
            _labelDot = new Ellipse { Width = 5, Height = 5, VerticalAlignment = VerticalAlignment.Center };
            _nameText.FontSize = 11.5;
            var labelRow = new StackPanel
            {
                Orientation = Orientation.Horizontal,
                Spacing = 5,
                HorizontalAlignment = HorizontalAlignment.Center,
                Children = { _labelDot, _nameText },
            };
            root.Children.Add(labelRow);

            _knobCanvas = new Canvas { Width = KnobWidth, Height = KnobHeight, IsHitTestVisible = false };
            _ticks = new Line[TickCount];
            for (var i = 0; i < TickCount; i++)
            {
                var t = i / (double)(TickCount - 1);
                var deg = SweepStartDeg + t * SweepSpanDeg;
                var major = i == 0 || i == TickCount - 1 || i == TickCount / 2;
                var inner = ArcRadius + 4.5;
                var outer = ArcRadius + (major ? 8.2 : 6.6);
                var p0 = PointOnCircle(KnobCx, KnobCy, inner, deg);
                var p1 = PointOnCircle(KnobCx, KnobCy, outer, deg);
                var tick = new Line
                {
                    X1 = p0.X, Y1 = p0.Y, X2 = p1.X, Y2 = p1.Y,
                    Stroke = major ? _tickMajorBrush : _tickMinorBrush,
                    StrokeThickness = major ? 1.4 : 1.0,
                    StrokeStartLineCap = PenLineCap.Round,
                    StrokeEndLineCap = PenLineCap.Round,
                    IsHitTestVisible = false,
                };
                _ticks[i] = tick;
                _knobCanvas.Children.Add(tick);
            }

            _labelDot.Fill = _accentBrush;

            _knobDefaultPip = new Ellipse { Width = 3.5, Height = 3.5, Fill = _tickMajorBrush, IsHitTestVisible = false };
            _knobCanvas.Children.Add(_knobDefaultPip);

            _arcBg = new PathShape
            {
                Stroke = _trackBrush,
                StrokeThickness = 3.25,
                StrokeStartLineCap = PenLineCap.Round,
                StrokeEndLineCap = PenLineCap.Round,
                Data = BuildArcGeometry(KnobCx, KnobCy, ArcRadius, SweepStartDeg, SweepStartDeg + SweepSpanDeg),
                IsHitTestVisible = false,
            };
            _knobCanvas.Children.Add(_arcBg);

            _arcFillSegment = new ArcSegment
            {
                Size = new Size(ArcRadius, ArcRadius),
                SweepDirection = SweepDirection.Clockwise,
            };
            _arcFillFigure = new PathFigure { IsClosed = false, IsFilled = false };
            _arcFillFigure.Segments.Add(_arcFillSegment);
            var fillGeometry = new PathGeometry();
            fillGeometry.Figures.Add(_arcFillFigure);

            _arcFill = new PathShape
            {
                Stroke = _accentBrush,
                StrokeThickness = 3.25,
                StrokeStartLineCap = PenLineCap.Round,
                StrokeEndLineCap = PenLineCap.Round,
                Data = fillGeometry,
                IsHitTestVisible = false,
            };
            _knobCanvas.Children.Add(_arcFill);

            _capOuter = new Ellipse
            {
                Width = CapRadius * 2,
                Height = CapRadius * 2,
                Fill = _capFillBrush,
                Stroke = _capStrokeBrush,
                StrokeThickness = 1.25,
                IsHitTestVisible = false,
            };
            Canvas.SetLeft(_capOuter, KnobCx - CapRadius);
            Canvas.SetTop(_capOuter, KnobCy - CapRadius);
            _knobCanvas.Children.Add(_capOuter);

            _capDish = new Ellipse
            {
                Width = DishRadius * 2,
                Height = DishRadius * 2,
                Fill = _dishFillBrush,
                Stroke = _dishStrokeBrush,
                StrokeThickness = 1,
                IsHitTestVisible = false,
            };
            Canvas.SetLeft(_capDish, KnobCx - DishRadius);
            Canvas.SetTop(_capDish, KnobCy - DishRadius);
            _knobCanvas.Children.Add(_capDish);

            _pointer = new Line
            {
                Stroke = _pointerBrush,
                StrokeThickness = 2.6,
                StrokeStartLineCap = PenLineCap.Round,
                StrokeEndLineCap = PenLineCap.Round,
                IsHitTestVisible = false,
            };
            _knobCanvas.Children.Add(_pointer);

            _centerDot = new Ellipse { Width = 4.5, Height = 4.5, Fill = _centerBrush, IsHitTestVisible = false };
            Canvas.SetLeft(_centerDot, KnobCx - 2.25);
            Canvas.SetTop(_centerDot, KnobCy - 2.25);
            _knobCanvas.Children.Add(_centerDot);

            _hitHost = new Grid
            {
                Width = KnobWidth,
                Height = KnobHeight,
                HorizontalAlignment = HorizontalAlignment.Center,
                Background = new SolidColorBrush(Colors.Transparent),
                Children = { _knobCanvas },
            };
            ToolTipService.SetToolTip(_hitHost, "Drag up/down to turn · Shift for fine · Double-click to reset");
            root.Children.Add(_hitHost);
            root.Children.Add(valueSlot);
            Content = root;
        }
        else
        {
            var root = new StackPanel { Spacing = 2 };

            var header = new Grid { ColumnSpacing = 8, MinHeight = 24 };
            header.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            header.Children.Add(_nameText);
            header.Children.Add(valueSlot);
            Grid.SetColumn(valueSlot, 1);
            root.Children.Add(header);

            _trackBg = new Rectangle { Height = TrackHeight, RadiusX = 3, RadiusY = 3, Fill = _trackBrush, IsHitTestVisible = false };
            _defaultTick = new Rectangle { Width = 2, Height = 10, RadiusX = 1, RadiusY = 1, Fill = _tickMajorBrush, IsHitTestVisible = false };
            _trackFill = new Rectangle { Height = TrackHeight, RadiusX = 3, RadiusY = 3, Fill = _accentBrush, IsHitTestVisible = false };
            _thumb = new Ellipse
            {
                Width = ThumbNormal,
                Height = ThumbNormal,
                Fill = _capFillBrush,
                Stroke = _capStrokeBrush,
                StrokeThickness = 2,
                IsHitTestVisible = false,
            };

            _trackCanvas = new Canvas { Height = HitHeight, IsHitTestVisible = false };
            _trackCanvas.Children.Add(_trackBg);
            _trackCanvas.Children.Add(_defaultTick);
            _trackCanvas.Children.Add(_trackFill);
            _trackCanvas.Children.Add(_thumb);

            _hitHost = new Grid
            {
                Height = HitHeight,
                Background = new SolidColorBrush(Colors.Transparent),
                Children = { _trackCanvas },
            };
            ToolTipService.SetToolTip(_hitHost, "Drag to adjust · Shift for fine · Double-click to reset");
            _hitHost.SizeChanged += (_, _) => UpdateGeometry();
            root.Children.Add(_hitHost);
            Content = root;
        }

        _hitHost.PointerEntered += (_, _) => { _hovered = true; UpdateVisuals(); };
        _hitHost.PointerExited += (_, _) => { _hovered = false; UpdateVisuals(); };
        _hitHost.PointerPressed += OnPointerPressed;
        _hitHost.PointerMoved += OnPointerMoved;
        _hitHost.PointerReleased += OnPointerReleased;
        _hitHost.PointerCaptureLost += (_, _) => { _dragging = false; UpdateVisuals(); };
        _hitHost.PointerWheelChanged += OnPointerWheel;

        KeyDown += OnControlKeyDown;
        ActualThemeChanged += (_, _) => UpdateVisuals();
        IsEnabledChanged += (_, _) => { Opacity = IsEnabled ? 1 : 0.45; UpdateVisuals(); };
        UpdateVisuals();
    }

    public ParameterVisual Visual => _visual;
    public double Value => _value;

    public void SetValue(double value)
    {
        var clamped = Math.Clamp(value, _min, _max);
        if (_valueInitialized && Math.Abs(clamped - _value) < 1e-6) { return; }
        _valueInitialized = true;
        _value = clamped;
        _norm = ToNorm(clamped);
        if (!_editing)
        {
            var text = _format(_value);
            if (_valueText.Text != text)
            {
                _valueText.Text = text;
                AutomationProperties.SetItemStatus(this, text);
            }
        }
        UpdateGeometry();
    }

    public void SetAppearance(bool highContrast, Color? accentOverride = null)
    {
        if (_highContrast == highContrast && Nullable.Equals(_accentOverride, accentOverride)) { return; }
        _highContrast = highContrast;
        _accentOverride = accentOverride;
        UpdateVisuals();
    }

    private void OnPointerPressed(object sender, PointerRoutedEventArgs e)
    {
        if (!IsEnabled) { return; }
        var point = e.GetCurrentPoint(_hitHost);
        if (!point.Properties.IsLeftButtonPressed) { return; }

        Focus(FocusState.Pointer);
        var pos = point.Position;
        var now = Environment.TickCount64;
        var doubleClick = now - _lastPressTicks < 420 && double.Hypot(pos.X - _lastPress.X, pos.Y - _lastPress.Y) < 6;
        _lastPressTicks = doubleClick ? 0 : now;
        _lastPress = pos;

        if (doubleClick || e.KeyModifiers.HasFlag(VirtualKeyModifiers.Control))
        {
            ApplyValue(_defaultValue);
            e.Handled = true;
            return;
        }

        _dragging = _hitHost.CapturePointer(e.Pointer);
        _lastPointerX = pos.X;
        _lastPointerY = pos.Y;
        if (_visual == ParameterVisual.Knob || e.KeyModifiers.HasFlag(VirtualKeyModifiers.Shift))
        {
            _dragNorm = _norm;
        }
        else
        {
            _dragNorm = PositionToNormalized(pos.X);
            ApplyNormalized(_dragNorm);
        }
        UpdateVisuals();
        e.Handled = true;
    }

    private void OnPointerMoved(object sender, PointerRoutedEventArgs e)
    {
        if (!_dragging || !IsEnabled) { return; }
        var pos = e.GetCurrentPoint(_hitHost).Position;
        var dx = pos.X - _lastPointerX;
        var dy = pos.Y - _lastPointerY;
        _lastPointerX = pos.X;
        _lastPointerY = pos.Y;

        if (_visual == ParameterVisual.Knob)
        {
            var fine = e.KeyModifiers.HasFlag(VirtualKeyModifiers.Shift);
            var span = fine ? 1400.0 : 150.0;
            // Vertical drag is primary (up = increase), with a gentle horizontal assist.
            var delta = (-dy + dx * 0.35) / span;
            _dragNorm = Math.Clamp(_dragNorm + delta, 0, 1);
            ApplyNormalized(_dragNorm);
            e.Handled = true;
            return;
        }

        var usable = UsableTrackWidth();
        if (usable <= 1) { return; }

        if (e.KeyModifiers.HasFlag(VirtualKeyModifiers.Shift))
        {
            // Fine-tune relative delta (10x finer) without jumping or losing sub-step drag.
            _dragNorm = Math.Clamp(_dragNorm + (dx / usable) * 0.1, 0, 1);
            ApplyNormalized(_dragNorm);
        }
        else
        {
            _dragNorm = PositionToNormalized(pos.X);
            ApplyNormalized(_dragNorm);
        }
        e.Handled = true;
    }

    private void OnPointerReleased(object sender, PointerRoutedEventArgs e)
    {
        if (!_dragging) { return; }
        _dragging = false;
        _hitHost.ReleasePointerCapture(e.Pointer);
        UpdateVisuals();
        e.Handled = true;
    }

    private void OnPointerWheel(object sender, PointerRoutedEventArgs e)
    {
        // Only adjust via wheel when focused or with Shift/Ctrl held, so normal pane scrolling works smoothly.
        var hasMod = e.KeyModifiers.HasFlag(VirtualKeyModifiers.Shift) || e.KeyModifiers.HasFlag(VirtualKeyModifiers.Control);
        if (!IsEnabled || (FocusState == FocusState.Unfocused && !hasMod)) { return; }
        var delta = e.GetCurrentPoint(_hitHost).Properties.MouseWheelDelta;
        if (delta == 0) { return; }
        var stepNorm = e.KeyModifiers.HasFlag(VirtualKeyModifiers.Shift) ? 0.0025 : 0.015;
        ApplyNormalized(Math.Clamp(_norm + Math.Sign(delta) * stepNorm, 0, 1));
        e.Handled = true;
    }

    private void OnControlKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (!IsEnabled || _editing) { return; }
        var fine = (InputKeyboardSource.GetKeyStateForCurrentThread(VirtualKey.Shift) & Windows.UI.Core.CoreVirtualKeyStates.Down) != 0;
        var step = fine ? 0.0025 : 0.015;
        switch (e.Key)
        {
            case VirtualKey.Left or VirtualKey.Down:
                ApplyNormalized(Math.Clamp(_norm - step, 0, 1));
                e.Handled = true;
                break;
            case VirtualKey.Right or VirtualKey.Up:
                ApplyNormalized(Math.Clamp(_norm + step, 0, 1));
                e.Handled = true;
                break;
            case VirtualKey.PageDown:
                ApplyNormalized(Math.Clamp(_norm - 0.1, 0, 1));
                e.Handled = true;
                break;
            case VirtualKey.PageUp:
                ApplyNormalized(Math.Clamp(_norm + 0.1, 0, 1));
                e.Handled = true;
                break;
            case VirtualKey.Home:
                ApplyValue(_min);
                e.Handled = true;
                break;
            case VirtualKey.End:
                ApplyValue(_max);
                e.Handled = true;
                break;
            case VirtualKey.Enter or VirtualKey.F2:
                BeginInlineEdit();
                e.Handled = true;
                break;
        }
    }

    private void BeginInlineEdit()
    {
        if (!IsEnabled || _editing) { return; }
        _editing = true;
        _editor.Text = _value.ToString(_step < 0.1 ? "0.###" : _step < 1 ? "0.##" : "0.#");
        _valueButton.Visibility = Visibility.Collapsed;
        _editor.Visibility = Visibility.Visible;
        _editor.Focus(FocusState.Programmatic);
        _editor.SelectAll();
    }

    private void OnEditorKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (e.Key == VirtualKey.Enter)
        {
            CommitInlineEdit();
            e.Handled = true;
        }
        else if (e.Key == VirtualKey.Escape)
        {
            CancelInlineEdit();
            e.Handled = true;
        }
    }

    private void CommitInlineEdit()
    {
        if (!_editing) { return; }
        var text = _editor.Text;
        CancelInlineEdit();
        if (EffectResponse.TryParseParameter(text, _min, _max, out var parsed))
        {
            ApplyValue(parsed);
        }
    }

    private void CancelInlineEdit()
    {
        if (!_editing) { return; }
        _editing = false;
        _editor.Visibility = Visibility.Collapsed;
        _valueButton.Visibility = Visibility.Visible;
        _valueText.Text = _format(_value);
    }

    /// <summary>
    /// Where a value sits on the control, 0 to 1. A bipolar range that is not
    /// symmetric (gain from -60 to +24 dB) puts 0 in the middle, with each side
    /// spread over its half, so "no change" points straight up on a knob.
    /// </summary>
    private double ToNorm(double value) => ParameterScale.ToNorm(value, _min, _max, _logarithmic, _bipolar);

    private double FromNorm(double norm) => ParameterScale.FromNorm(norm, _min, _max, _logarithmic, _bipolar);

    private void ApplyNormalized(double normalized)
    {
        var raw = FromNorm(normalized);
        var snapped = Math.Clamp(Math.Round(raw / _step) * _step, _min, _max);
        if (Math.Abs(snapped) < _step * 0.5 && _min < 0 && _max > 0) { snapped = 0; }
        ApplyValue(snapped);
    }

    private void ApplyValue(double value)
    {
        var clamped = Math.Clamp(value, _min, _max);
        if (Math.Abs(clamped - _value) < 1e-6) { return; }
        SetValue(clamped);
        _changed(clamped);
    }

    private double UsableTrackWidth() => Math.Max(1, _hitHost.ActualWidth - ThumbActive);

    private double PositionToNormalized(double x)
    {
        var pad = ThumbActive / 2.0;
        return Math.Clamp((x - pad) / UsableTrackWidth(), 0, 1);
    }

    private Color ResolveAccent(bool dark)
    {
        var contrastInk = Application.Current.Resources["ProgressBarForeground"] as SolidColorBrush;
        if (_highContrast && contrastInk is { } contrast) { return contrast.Color; }
        if (_accentOverride is { } ov) { return ov; }
        if (_roleAccent is { } role)
        {
            // Deepen bright dark-theme role colors slightly on light backgrounds for crisp legibility.
            return dark ? role : Color.FromArgb(255, (byte)(role.R * 0.65), (byte)(role.G * 0.65), (byte)(role.B * 0.65));
        }
        return dark ? Color.FromArgb(255, 166, 255, 0) : Color.FromArgb(255, 63, 115, 0);
    }

    private void UpdateVisuals()
    {
        var dark = ActualTheme != ElementTheme.Light;
        var accentColor = ResolveAccent(dark);
        _accentBrush.Color = accentColor;

        if (_visual == ParameterVisual.Knob)
        {
            _trackBrush.Color = _highContrast
                ? (dark ? Color.FromArgb(120, 255, 255, 255) : Color.FromArgb(120, 0, 0, 0))
                : dark
                    ? Color.FromArgb((byte)(_hovered || _dragging ? 54 : 36), 255, 255, 255)
                    : Color.FromArgb((byte)(_hovered || _dragging ? 44 : 28), 0, 0, 0);

            _tickMinorBrush.Color = dark ? Color.FromArgb(42, 255, 255, 255) : Color.FromArgb(48, 0, 0, 0);
            _tickMajorBrush.Color = dark ? Color.FromArgb(92, 255, 255, 255) : Color.FromArgb(96, 0, 0, 0);

            _capFillBrush.Color = dark
                ? (_dragging ? Color.FromArgb(255, 34, 38, 34) : _hovered ? Color.FromArgb(255, 32, 35, 32) : Color.FromArgb(255, 26, 29, 26))
                : (_dragging ? Color.FromArgb(255, 236, 240, 232) : _hovered ? Color.FromArgb(255, 244, 247, 242) : Color.FromArgb(255, 248, 250, 246));
            _capStrokeBrush.Color = _dragging
                ? accentColor
                : _hovered
                    ? (dark ? Color.FromArgb(140, 255, 255, 255) : Color.FromArgb(120, 0, 0, 0))
                    : (dark ? Color.FromArgb(64, 255, 255, 255) : Color.FromArgb(56, 0, 0, 0));

            _dishFillBrush.Color = dark ? Color.FromArgb(255, 20, 22, 20) : Color.FromArgb(255, 238, 241, 235);
            _dishStrokeBrush.Color = dark ? Color.FromArgb(24, 255, 255, 255) : Color.FromArgb(24, 0, 0, 0);

            _pointerBrush.Color = _dragging || _hovered
                ? accentColor
                : dark ? Color.FromArgb(245, 242, 246, 240) : Color.FromArgb(240, 24, 28, 24);
            _centerBrush.Color = dark ? Color.FromArgb(72, 255, 255, 255) : Color.FromArgb(64, 0, 0, 0);

            ProtectedCursor = _dragging ? VerticalDragCursor : _hovered ? HandCursor : null;
            UpdateGeometry();
            return;
        }

        _trackBrush.Color = _highContrast
            ? (dark ? Color.FromArgb(120, 255, 255, 255) : Color.FromArgb(120, 0, 0, 0))
            : dark
                ? Color.FromArgb((byte)(_hovered || _dragging ? 44 : 28), 255, 255, 255)
                : Color.FromArgb((byte)(_hovered || _dragging ? 38 : 24), 0, 0, 0);

        _tickMajorBrush.Color = dark ? Color.FromArgb(72, 255, 255, 255) : Color.FromArgb(72, 0, 0, 0);
        _capFillBrush.Color = _dragging
            ? accentColor
            : dark ? Color.FromArgb(255, 242, 245, 240) : Color.FromArgb(255, 255, 255, 255);
        _capStrokeBrush.Color = _hovered || _dragging
            ? accentColor
            : dark ? Color.FromArgb(200, 18, 20, 18) : Color.FromArgb(140, 0, 0, 0);

        if (_thumb is not null)
        {
            var size = _hovered || _dragging ? ThumbActive : ThumbNormal;
            if (Math.Abs(_thumb.Width - size) > 0.1)
            {
                _thumb.Width = size;
                _thumb.Height = size;
            }
        }
        ProtectedCursor = _dragging ? HorizontalDragCursor : _hovered ? HandCursor : null;
        UpdateGeometry();
    }

    private void UpdateGeometry()
    {
        if (_visual == ParameterVisual.Knob)
        {
            var valueAngle = SweepStartDeg + _norm * SweepSpanDeg;
            var originNorm = _bipolar && _min < 0 && _max > 0
                ? ToNorm(0)
                : 0;
            var originAngle = SweepStartDeg + originNorm * SweepSpanDeg;
            var a0 = Math.Min(originAngle, valueAngle);
            var a1 = Math.Max(originAngle, valueAngle);

            if (_arcFill is not null && _arcFillFigure is not null && _arcFillSegment is not null)
            {
                if (a1 - a0 < 0.75)
                {
                    _arcFill.Visibility = Visibility.Collapsed;
                }
                else
                {
                    _arcFill.Visibility = Visibility.Visible;
                    _arcFillFigure.StartPoint = PointOnCircle(KnobCx, KnobCy, ArcRadius, a0);
                    _arcFillSegment.Point = PointOnCircle(KnobCx, KnobCy, ArcRadius, a1);
                    _arcFillSegment.IsLargeArc = (a1 - a0) > 180.0;
                }
            }

            if (_pointer is not null)
            {
                var p0 = PointOnCircle(KnobCx, KnobCy, 5.5, valueAngle);
                var p1 = PointOnCircle(KnobCx, KnobCy, CapRadius - 3.2, valueAngle);
                _pointer.X1 = p0.X;
                _pointer.Y1 = p0.Y;
                _pointer.X2 = p1.X;
                _pointer.Y2 = p1.Y;
            }

            if (_knobDefaultPip is not null)
            {
                var defaultNorm = ToNorm(_defaultValue);
                var showPip = _bipolar || (defaultNorm > 0.02 && defaultNorm < 0.98);
                _knobDefaultPip.Visibility = showPip ? Visibility.Visible : Visibility.Collapsed;
                if (showPip)
                {
                    var deg = SweepStartDeg + defaultNorm * SweepSpanDeg;
                    var p = PointOnCircle(KnobCx, KnobCy, ArcRadius + 5.5, deg);
                    Canvas.SetLeft(_knobDefaultPip, p.X - _knobDefaultPip.Width / 2.0);
                    Canvas.SetTop(_knobDefaultPip, p.Y - _knobDefaultPip.Height / 2.0);
                }
            }
            return;
        }

        var width = _hitHost.ActualWidth;
        if (width <= ThumbActive || _trackBg is null || _defaultTick is null || _trackFill is null || _thumb is null) { return; }
        var pad = ThumbActive / 2.0;
        var usable = width - ThumbActive;
        var trackTop = (HitHeight - TrackHeight) / 2.0;

        Canvas.SetLeft(_trackBg, pad);
        Canvas.SetTop(_trackBg, trackTop);
        _trackBg.Width = usable;

        var faderDefaultNorm = ToNorm(_defaultValue);
        var showTick = _bipolar || (faderDefaultNorm > 0.02 && faderDefaultNorm < 0.98);
        _defaultTick.Visibility = showTick ? Visibility.Visible : Visibility.Collapsed;
        if (showTick)
        {
            Canvas.SetLeft(_defaultTick, pad + faderDefaultNorm * usable - 1);
            Canvas.SetTop(_defaultTick, (HitHeight - _defaultTick.Height) / 2.0);
        }

        var faderOriginNorm = _bipolar && _min < 0 && _max > 0
            ? ToNorm(0)
            : 0;
        var startX = pad + Math.Min(faderOriginNorm, _norm) * usable;
        var endX = pad + Math.Max(faderOriginNorm, _norm) * usable;
        Canvas.SetLeft(_trackFill, startX);
        Canvas.SetTop(_trackFill, trackTop);
        _trackFill.Width = Math.Max(0, endX - startX);

        var thumbX = pad + _norm * usable;
        Canvas.SetLeft(_thumb, thumbX - _thumb.Width / 2.0);
        Canvas.SetTop(_thumb, (HitHeight - _thumb.Height) / 2.0);
    }

    private static Point PointOnCircle(double cx, double cy, double radius, double degrees)
    {
        var rad = degrees * (Math.PI / 180.0);
        return new Point(cx + radius * Math.Cos(rad), cy + radius * Math.Sin(rad));
    }

    private static PathGeometry BuildArcGeometry(double cx, double cy, double radius, double startDeg, double endDeg)
    {
        var sweep = endDeg - startDeg;
        var start = PointOnCircle(cx, cy, radius, startDeg);
        var end = PointOnCircle(cx, cy, radius, endDeg);
        var segment = new ArcSegment
        {
            Point = end,
            Size = new Size(radius, radius),
            IsLargeArc = sweep > 180.0,
            SweepDirection = SweepDirection.Clockwise,
        };
        var figure = new PathFigure
        {
            StartPoint = start,
            IsClosed = false,
            IsFilled = false,
        };
        figure.Segments.Add(segment);
        var geometry = new PathGeometry();
        geometry.Figures.Add(figure);
        return geometry;
    }
}
