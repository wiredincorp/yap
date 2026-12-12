using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;
using Windows.Foundation;

namespace MicChain.App;

/// <summary>
/// A level meter with real meter ballistics. The engine reports peaks about 20
/// times a second; drawing those raw makes the bar jump. Here the bar rises
/// instantly, falls at a steady rate, and a peak-hold line lingers, all animated
/// at the display's frame rate.
/// </summary>
public sealed class LevelMeter : UserControl
{
    public const double FloorDb = -60;
    private const double ReleaseDbPerSecond = 24;
    private const double HoldSeconds = 1.5;
    private const double HoldReleaseDbPerSecond = 12;

    private readonly Grid _track = new() { Height = 10, CornerRadius = new(5), VerticalAlignment = VerticalAlignment.Center };
    private readonly Rectangle _fill = new() { HorizontalAlignment = HorizontalAlignment.Left };
    private readonly Rectangle _hold = new() { Width = 2, HorizontalAlignment = HorizontalAlignment.Left, Opacity = 0 };
    // The speaking-level target band (GainHint): shaded where the bar is empty, and its
    // edges drawn over the bar so they still show while it fills.
    private readonly Rectangle _band = new() { HorizontalAlignment = HorizontalAlignment.Left, Visibility = Visibility.Collapsed };
    private readonly Rectangle _bandLow = new() { Width = 1, HorizontalAlignment = HorizontalAlignment.Left, Visibility = Visibility.Collapsed };
    private readonly Rectangle _bandHigh = new() { Width = 1, HorizontalAlignment = HorizontalAlignment.Left, Visibility = Visibility.Collapsed };
    private readonly RectangleGeometry _clip = new();
    private readonly TranslateTransform _holdPosition = new();
    private readonly TextBlock _value = TextStyles.Text("", TextStyles.SecondaryCaption);
    private double _target = FloorDb, _shown = FloorDb, _held = FloorDb;
    private double _holdAge;
    private TimeSpan? _lastFrame;
    private double _textAge;
    private bool _animating;
    private long _lastPeakAt;
    private double _lastClipWidth = -1, _lastHoldX = -1, _lastHoldOpacity = -1;
    private string _lastText = "";
    private readonly Grid _root = new() { ColumnSpacing = 12 };
    private readonly TextBlock _name;
    private readonly string _label;
    private bool _compact;

    /// <param name="label">Shown beside the bar, e.g. "Input".</param>
    /// <param name="automationId">Stable ID for UI Automation.</param>
    public LevelMeter(string label, string automationId)
    {
        AutomationProperties.SetName(this, $"{label} level");
        AutomationProperties.SetAutomationId(this, automationId);
        // Fixed label and value columns keep both bars aligned and stop the
        // bar from shifting as the readout changes.
        _label = label;
        var root = _root;
        root.ColumnDefinitions.Add(new() { Width = new(44) });
        root.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        root.ColumnDefinitions.Add(new() { Width = new(36) });
        var name = _name = TextStyles.Text(label, TextStyles.SecondaryCaption);
        name.VerticalAlignment = VerticalAlignment.Center;
        root.Children.Add(name);
        _value.TextAlignment = TextAlignment.Right;
        _value.VerticalAlignment = VerticalAlignment.Center;
        _track.Children.Add(_band);
        _track.Children.Add(_fill);
        _track.Children.Add(_bandLow);
        _track.Children.Add(_bandHigh);
        _track.Children.Add(_hold);
        _fill.Clip = _clip;
        _hold.RenderTransform = _holdPosition;
        root.Children.Add(_track); Grid.SetColumn(_track, 1);
        root.Children.Add(_value); Grid.SetColumn(_value, 2);
        Content = root;
        _track.SizeChanged += (_, _) => { UpdateTrackSize(); Draw(); };
        Loaded += (_, _) => { ApplyColors(); UpdateTrackSize(); Draw(); };
        ActualThemeChanged += (_, _) => ApplyColors();
        Unloaded += (_, _) => Stop();
        ShowText();
    }

    /// <summary>
    /// A smaller meter for the footer: a short label ("In", "Out"), a slightly
    /// thinner bar and tighter columns. The bar stays thick enough to read at a
    /// glance; two of them still fit the height of one footer control.
    /// </summary>
    public bool Compact
    {
        get => _compact;
        set
        {
            if (_compact == value) { return; }
            _compact = value;
            _name.Text = value ? ShortLabel(_label) : _label;
            _root.ColumnSpacing = value ? 8 : 12;
            _root.ColumnDefinitions[0].Width = new(value ? 26 : 44);
            _root.ColumnDefinitions[2].Width = new(value ? 32 : 36);
            _track.Height = value ? 7 : 10;
            _track.CornerRadius = new(value ? 3.5 : 5);
        }
    }

    /// <summary>
    /// Shows the speaking-level target band: where the peaks should sit when you talk
    /// normally. For input meters; output depends on the effects.
    /// </summary>
    public bool ShowsTarget
    {
        get => _band.Visibility == Visibility.Visible;
        set
        {
            var visibility = value ? Visibility.Visible : Visibility.Collapsed;
            _band.Visibility = _bandLow.Visibility = _bandHigh.Visibility = visibility;
            TargetHelp = value ? GainHint.BandHelp : null;
            UpdateTrackSize();
        }
    }

    /// <summary>The meter's tooltip and help text; <see cref="ShowsTarget"/> sets the band's.</summary>
    public string? TargetHelp
    {
        get => ToolTipService.GetToolTip(this) as string;
        set
        {
            ToolTipService.SetToolTip(this, value);
            AutomationProperties.SetHelpText(this, value ?? "");
        }
    }

    private static string ShortLabel(string label) => label switch
    {
        "Input" => "In",
        "Output" => "Out",
        _ => label,
    };

    /// <summary>The newest peak, in dBFS.</summary>
    public void Push(double db)
    {
        _target = Math.Clamp(double.IsFinite(db) ? db : FloorDb, FloorDb, 6);
        if (!_animating && _target == FloorDb && _shown == FloorDb && _held == FloorDb) { return; }
        _lastPeakAt = Environment.TickCount64;
        if (_target > _shown) { _shown = _target; }
        if (_target >= _held) { _held = _target; _holdAge = 0; }
        Start();
    }

    /// <summary>Drops to silence, as when audio stops.</summary>
    public void Reset()
    {
        _target = _shown = _held = FloorDb;
        Stop(); Draw(); ShowText();
    }

    private void Start()
    {
        if (_animating) { return; }
        _animating = true; _lastFrame = null;
        CompositionTarget.Rendering += OnFrame;
    }

    private void Stop()
    {
        if (!_animating) { return; }
        _animating = false;
        CompositionTarget.Rendering -= OnFrame;
    }

    private void OnFrame(object? sender, object e)
    {
        var now = ((RenderingEventArgs)e).RenderingTime;
        var dt = _lastFrame is { } last ? Math.Clamp((now - last).TotalSeconds, 0, 0.1) : 0;
        _lastFrame = now;
        // A missing packet stream must not leave a live-looking peak on screen.
        if (Environment.TickCount64 - _lastPeakAt > 350) { _target = FloorDb; }
        _shown = Math.Max(_target, _shown - ReleaseDbPerSecond * dt);
        _holdAge += dt;
        if (_holdAge > HoldSeconds) { _held = Math.Max(_shown, _held - HoldReleaseDbPerSecond * dt); }
        Draw();
        _textAge += dt;
        if (_textAge >= 0.12) { _textAge = 0; ShowText(); }
        if (_shown <= FloorDb && _held <= FloorDb) { Stop(); ShowText(); }
    }

    private static double Position(double db) => Math.Clamp((db - FloorDb) / -FloorDb, 0, 1);

    private void UpdateTrackSize()
    {
        var width = _track.ActualWidth;
        var height = _track.ActualHeight;
        if (width <= 0) { return; }
        _fill.Width = width;
        _fill.Height = height;
        _hold.Height = height;
        var low = width * Position(GainHint.TargetLowDb);
        var high = width * Position(GainHint.TargetHighDb);
        _band.Margin = new(low, 0, 0, 0);
        _band.Width = Math.Max(0, high - low);
        _band.Height = _bandLow.Height = _bandHigh.Height = height;
        _bandLow.Margin = new(low, 0, 0, 0);
        _bandHigh.Margin = new(Math.Max(0, high - 1), 0, 0, 0);
        _lastClipWidth = -1;
        _lastHoldX = -1;
    }

    private void Draw()
    {
        var width = _track.ActualWidth;
        var height = _track.ActualHeight;
        if (width <= 0) { return; }
        var clipWidth = width * Position(_shown);
        if (Math.Abs(clipWidth - _lastClipWidth) > 0.2 || _lastClipWidth < 0)
        {
            _lastClipWidth = clipWidth;
            _clip.Rect = new Rect(0, 0, clipWidth, height);
        }
        var holdX = Math.Max(0, width * Position(_held) - 2);
        if (Math.Abs(holdX - _lastHoldX) > 0.2 || _lastHoldX < 0)
        {
            _lastHoldX = holdX;
            _holdPosition.X = holdX;
        }
        var holdOpacity = _held > FloorDb ? 0.9 : 0.0;
        if (holdOpacity != _lastHoldOpacity)
        {
            _lastHoldOpacity = holdOpacity;
            _hold.Opacity = holdOpacity;
        }
    }

    private void ShowText()
    {
        var text = _held <= FloorDb ? "−∞" : $"{_held:0.0}";
        if (text != _lastText)
        {
            _lastText = text;
            _value.Text = text;
        }
    }

    private void ApplyColors()
    {
        var light = ActualTheme == ElementTheme.Light;
        _track.Background = new SolidColorBrush(light ? Windows.UI.Color.FromArgb(40, 0, 0, 0) : Windows.UI.Color.FromArgb(46, 255, 255, 255));
        var green = light ? Windows.UI.Color.FromArgb(255, 74, 140, 0) : Windows.UI.Color.FromArgb(255, 166, 255, 0);
        var brush = new LinearGradientBrush { StartPoint = new(0, 0), EndPoint = new(1, 0) };
        // -60..-12 dB green, -12..-3 dB amber, above -3 dB red.
        brush.GradientStops.Add(new GradientStop { Color = green, Offset = 0 });
        brush.GradientStops.Add(new GradientStop { Color = green, Offset = Position(-12) });
        brush.GradientStops.Add(new GradientStop { Color = Windows.UI.Color.FromArgb(255, 255, 196, 0), Offset = Position(-11) });
        brush.GradientStops.Add(new GradientStop { Color = Windows.UI.Color.FromArgb(255, 255, 196, 0), Offset = Position(-3) });
        brush.GradientStops.Add(new GradientStop { Color = Windows.UI.Color.FromArgb(255, 255, 77, 77), Offset = Position(-2.5) });
        brush.GradientStops.Add(new GradientStop { Color = Windows.UI.Color.FromArgb(255, 255, 77, 77), Offset = 1 });
        _fill.Fill = brush;
        var band = light ? Windows.UI.Color.FromArgb(255, 74, 140, 0) : Windows.UI.Color.FromArgb(255, 166, 255, 0);
        _band.Fill = new SolidColorBrush(band) { Opacity = light ? 0.22 : 0.18 };
        var edge = new SolidColorBrush(light ? Windows.UI.Color.FromArgb(255, 30, 30, 30) : Windows.UI.Color.FromArgb(255, 240, 240, 240)) { Opacity = 0.55 };
        _bandLow.Fill = _bandHigh.Fill = edge;
        _hold.Fill = new SolidColorBrush(light ? Windows.UI.Color.FromArgb(255, 30, 30, 30) : Windows.UI.Color.FromArgb(255, 240, 240, 240));
    }
}
