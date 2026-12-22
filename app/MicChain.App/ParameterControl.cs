using Microsoft.UI;
using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Automation.Provider;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Documents;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;
using Windows.Foundation;
using Windows.System;
using Windows.UI;

namespace MicChain.App;

internal enum ParameterVisual { Fader, Knob }

/// <summary>
/// Precision audio parameter control: a linear fader, or a rotary encoder
/// drawn like a hardware one (a flat cap with a notch, inside a ring of dots
/// that light from the origin to the value in the parameter's colour). Both
/// fill from zero on bipolar ranges and take Shift fine-tuning,
/// double-click / Ctrl-click reset to default and click-to-type entry.
/// </summary>
internal sealed partial class ParameterControl : UserControl
{
    // Fader geometry.
    private const double TrackHeight = 6, HitHeight = 26, ThumbNormal = 14, ThumbActive = 16;

    // Rotary knob geometry (270° sweep: 135° bottom-left clockwise to 405° bottom-right).
    private const double KnobWidth = 76, KnobHeight = 64, KnobCx = 38, KnobCy = 35;
    private const double RingRadius = 27, DotSize = 2.6, CapRadius = 18;
    private const double SweepStartDeg = 135.0, SweepSpanDeg = 270.0;
    /// <summary>One dot every 10° of the sweep, both ends included.</summary>
    private const int DotCount = 28;
    private const byte DotOff = 0, DotDefault = 1, DotLit = 2;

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
    private readonly Canvas? _knobCanvas;
    private readonly Ellipse[]? _dots;
    /// <summary>What each dot shows now, so a turn only repaints the dots that change.</summary>
    private readonly byte[]? _dotStates;
    private readonly Ellipse? _cap;
    private readonly Line? _notch;

    // Cached mutable brushes (zero COM SolidColorBrush allocations after construction).
    private readonly SolidColorBrush _accentBrush = new();
    private readonly SolidColorBrush _trackBrush = new();
    private readonly SolidColorBrush _tickMajorBrush = new();
    private readonly SolidColorBrush _capFillBrush = new();
    private readonly SolidColorBrush _capStrokeBrush = new();
    private readonly SolidColorBrush _pointerBrush = new();

    private double _value;
    private double _norm;
    private double _dragNorm;
    private double _lastPointerX;
    private double _lastPointerY;
    private long _lastPressTicks;
    private Point _lastPress;
    private bool _dragging, _hovered, _editing, _highContrast, _valueInitialized;
    private Color? _accentOverride;

    internal void Explain(string hint)
    {
        AutomationProperties.SetHelpText(this, $"{hint} {AutomationProperties.GetHelpText(this)}");
        ToolTipService.SetToolTip(_nameText, hint);
        ToolTipService.SetToolTip(_hitHost, $"{hint}\nDrag up or down · Shift for fine control · Double-click to reset");
    }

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
        Typography.SetNumeralAlignment(_valueText, FontNumeralAlignment.Tabular);
        _valueButton = new Button
        {
            Content = _valueText,
            Style = TextStyles.Get("QuietButtonStyle"),
            Padding = new(8, 3, 8, 3),
            MinWidth = 0,
            MinHeight = 26,
            CornerRadius = new(8),
            VerticalAlignment = VerticalAlignment.Center,
            HorizontalAlignment = visual == ParameterVisual.Knob ? HorizontalAlignment.Center : HorizontalAlignment.Right,
        };
        AutomationProperties.SetName(_valueButton, $"Edit {effectLabel} {label} value");
        ToolTipService.SetToolTip(_valueButton, "Click to type an exact value");
        _valueButton.Click += (_, _) => BeginInlineEdit();

        _editor = new TextBox
        {
            MinWidth = 72,
            Width = visual == ParameterVisual.Knob ? 88 : 92,
            MinHeight = 26,
            Height = 26,
            Padding = new(6, 2, 6, 2),
            FontSize = 12,
            CornerRadius = new(8),
            TextAlignment = visual == ParameterVisual.Knob ? TextAlignment.Center : TextAlignment.Right,
            VerticalAlignment = VerticalAlignment.Center,
            HorizontalAlignment = visual == ParameterVisual.Knob ? HorizontalAlignment.Center : HorizontalAlignment.Right,
            Visibility = Visibility.Collapsed,
        };
        Typography.SetNumeralAlignment(_editor, FontNumeralAlignment.Tabular);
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

            // Label: a square pip in the parameter's colour and a concise caption.
            var pip = new Rectangle { Width = 6, Height = 6, RadiusX = 1.5, RadiusY = 1.5, Fill = _accentBrush, VerticalAlignment = VerticalAlignment.Center };
            var labelRow = new StackPanel
            {
                Orientation = Orientation.Horizontal,
                Spacing = 6,
                HorizontalAlignment = HorizontalAlignment.Center,
                Margin = new(0, 0, 0, 2),
                Children = { pip, _nameText },
            };
            root.Children.Add(labelRow);

            // The ring: a dot every 10°, lit from the origin to the value.
            _knobCanvas = new Canvas { Width = KnobWidth, Height = KnobHeight, IsHitTestVisible = false };
            _dots = new Ellipse[DotCount];
            _dotStates = new byte[DotCount];
            for (var i = 0; i < DotCount; i++)
            {
                var p = PointOnCircle(KnobCx, KnobCy, RingRadius, SweepStartDeg + i * SweepSpanDeg / (DotCount - 1));
                var dot = new Ellipse { Width = DotSize, Height = DotSize, Fill = _trackBrush, IsHitTestVisible = false };
                Canvas.SetLeft(dot, p.X - DotSize / 2);
                Canvas.SetTop(dot, p.Y - DotSize / 2);
                _dots[i] = dot;
                _knobCanvas.Children.Add(dot);
            }

            // The cap: one flat disc and a notch, no rim or shading.
            _cap = new Ellipse { Width = CapRadius * 2, Height = CapRadius * 2, Fill = _capFillBrush, IsHitTestVisible = false };
            Canvas.SetLeft(_cap, KnobCx - CapRadius);
            Canvas.SetTop(_cap, KnobCy - CapRadius);
            _knobCanvas.Children.Add(_cap);

            _notch = new Line
            {
                Stroke = _pointerBrush,
                StrokeThickness = 2.4,
                StrokeStartLineCap = PenLineCap.Round,
                StrokeEndLineCap = PenLineCap.Round,
                IsHitTestVisible = false,
            };
            _knobCanvas.Children.Add(_notch);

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

        var editItem = new MenuFlyoutItem { Text = "Edit value…", Icon = new FontIcon { Glyph = "\uE70F" } };
        editItem.Click += (_, _) => BeginInlineEdit();
        var resetItem = new MenuFlyoutItem { Text = "Reset to default", Icon = new FontIcon { Glyph = "\uE777" } };
        resetItem.Click += (_, _) => ApplyValue(_defaultValue);
        var contextMenu = new MenuFlyout { Items = { editItem, resetItem } };
        contextMenu.Opening += (_, _) =>
        {
            editItem.IsEnabled = IsEnabled;
            resetItem.IsEnabled = IsEnabled && Math.Abs(_value - _defaultValue) > 1e-6;
        };
        _hitHost.ContextFlyout = contextMenu;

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
        var previous = _value;
        var hadValue = _valueInitialized;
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
        if (hadValue && FrameworkElementAutomationPeer.FromElement(this) is { } peer)
        {
            peer.RaisePropertyChangedEvent(RangeValuePatternIdentifiers.ValueProperty, previous, clamped);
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
            var active = _hovered || _dragging;
            // Unlit dots, then the brighter dot at the default.
            _trackBrush.Color = _highContrast
                ? (dark ? Color.FromArgb(130, 255, 255, 255) : Color.FromArgb(130, 0, 0, 0))
                : dark
                    ? Color.FromArgb((byte)(active ? 56 : 38), 255, 255, 255)
                    : Color.FromArgb((byte)(active ? 52 : 34), 0, 0, 0);
            _tickMajorBrush.Color = dark ? Color.FromArgb(160, 255, 255, 255) : Color.FromArgb(150, 0, 0, 0);

            // A flat cap, a step lighter under the pointer and while turning.
            // Light theme: a dark cap, like a black encoder on a white panel.
            _capFillBrush.Color = dark
                ? (_dragging ? Color.FromArgb(255, 58, 61, 58) : _hovered ? Color.FromArgb(255, 50, 53, 50) : Color.FromArgb(255, 42, 44, 42))
                : (_dragging ? Color.FromArgb(255, 58, 60, 58) : _hovered ? Color.FromArgb(255, 44, 46, 44) : Color.FromArgb(255, 30, 32, 30));
            // The notch is white, and takes the parameter's colour while turning.
            _pointerBrush.Color = _dragging && !_highContrast ? accentColor : Color.FromArgb(255, 246, 246, 240);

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
            if (_dots is not null && _dotStates is not null)
            {
                // Lit from the origin (zero on a bipolar range, else the start)
                // to the value, so even the lowest value shows one dot.
                var originNorm = _bipolar && _min < 0 && _max > 0 ? ToNorm(0) : 0;
                var last = DotCount - 1;
                var from = (int)Math.Round(Math.Min(originNorm, _norm) * last);
                var to = (int)Math.Round(Math.Max(originNorm, _norm) * last);
                var defaultNorm = ToNorm(_defaultValue);
                var defaultDot = _bipolar || (defaultNorm > 0.02 && defaultNorm < 0.98) ? (int)Math.Round(defaultNorm * last) : -1;
                for (var i = 0; i < DotCount; i++)
                {
                    var state = i >= from && i <= to ? DotLit : i == defaultDot ? DotDefault : DotOff;
                    if (_dotStates[i] == state) { continue; }
                    _dotStates[i] = state;
                    _dots[i].Fill = state switch { DotLit => _accentBrush, DotDefault => _tickMajorBrush, _ => _trackBrush };
                }
            }

            if (_notch is not null)
            {
                var p0 = PointOnCircle(KnobCx, KnobCy, 7, valueAngle);
                var p1 = PointOnCircle(KnobCx, KnobCy, CapRadius - 4, valueAngle);
                _notch.X1 = p0.X;
                _notch.Y1 = p0.Y;
                _notch.X2 = p1.X;
                _notch.Y2 = p1.Y;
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

    protected override AutomationPeer OnCreateAutomationPeer() => new Peer(this);

    private sealed partial class Peer(ParameterControl owner) : FrameworkElementAutomationPeer(owner), IRangeValueProvider
    {
        protected override AutomationControlType GetAutomationControlTypeCore() => AutomationControlType.Slider;
        protected override string GetClassNameCore() => nameof(ParameterControl);
        protected override bool IsControlElementCore() => true;

        protected override object? GetPatternCore(PatternInterface patternInterface) =>
            patternInterface == PatternInterface.RangeValue ? this : base.GetPatternCore(patternInterface);

        public bool IsReadOnly => !owner.IsEnabled;
        public double LargeChange => Math.Max(owner._step, (owner._max - owner._min) * 0.1);
        public double Maximum => owner._max;
        public double Minimum => owner._min;
        public double SmallChange => owner._step;
        public double Value => owner._value;

        public void SetValue(double value)
        {
            if (!owner.IsEnabled) { return; }
            owner.ApplyValue(value);
        }
    }
}
