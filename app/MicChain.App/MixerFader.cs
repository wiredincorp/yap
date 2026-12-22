using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Windows.System;

namespace MicChain.App;

/// <summary>
/// One lane of a console strip: a level in one mix (OUT, what others hear, or MON, your own ears),
/// a slim meter of what that mix gets from the strip, a compact fader cap and a mono readout you
/// can click to type an exact percentage. Arrow keys move the focused fader by 1%, Page Up/Down
/// by 10%. An edit is sent once the fader rests; a refresh never moves a fader the user holds.
/// </summary>
internal sealed class MixerFader
{
    private readonly Slider _slider;
    private readonly TextBox _entry;
    private readonly TextBlock _label;
    private readonly ScaleTransform _meter = new() { ScaleY = 0 };
    private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromMilliseconds(120) };
    private readonly Func<double, Task> _send;
    private readonly bool _monitor, _windows;
    private int _level = 100, _shownLevel = -1;
    private bool _showing, _sending, _pending;
    private long _lastWindowsEdit;
    private string _name = string.Empty;
    private double _peak;

    public Grid Root { get; }
    public Slider Slider => _slider;

    public MixerFader(ResourceDictionary theme, string id, bool monitor, Func<double, Task> send, bool windows = false)
    {
        _send = send;
        _monitor = monitor;
        _windows = windows;
        _slider = new Slider
        {
            Style = MixerTheme.Style(theme, monitor ? "LaneMonitorFaderStyle" : "LaneFaderStyle"),
            StepFrequency = 1, SmallChange = 1, LargeChange = 10, HorizontalAlignment = HorizontalAlignment.Center,
        };
        // Fader-<id> and Exact-<id> stay the OUT lane's, as before; MON gets its own.
        AutomationProperties.SetAutomationId(_slider, (monitor ? "Monitor-" : "Fader-") + id);
        _entry = new TextBox
        {
            Style = MixerTheme.Style(theme, "ReadoutBoxStyle"), Width = 40, MaxLength = 4,
            HorizontalAlignment = HorizontalAlignment.Center, IsSpellCheckEnabled = false,
        };
        AutomationProperties.SetAutomationId(_entry, (monitor ? "ExactMonitor-" : "Exact-") + id);
        _label = new TextBlock
        {
            Text = windows ? "VOL" : monitor ? "MON" : "OUT", Style = MixerTheme.Style(theme, monitor ? "MonLabelStyle" : "OutLabelStyle"),
            HorizontalAlignment = HorizontalAlignment.Center,
        };
        var fill = new Border
        {
            RenderTransformOrigin = new(0.5, 1), RenderTransform = _meter,
            Style = MixerTheme.Style(theme, monitor ? "MonFillStyle" : "OutFillStyle"),
        };
        var meter = new Border
        {
            Width = 3, Margin = new(0, 7, 0, 7), Style = MixerTheme.Style(theme, "MeterTrackStyle"),
            Child = fill, HorizontalAlignment = HorizontalAlignment.Center,
        };
        ToolTipService.SetToolTip(meter, windows ? "Windows playback" : monitor ? "What your ears get from it" : "What others get from it");
        var body = new Grid { ColumnSpacing = 2, HorizontalAlignment = HorizontalAlignment.Center };
        body.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        body.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        body.Children.Add(meter);
        body.Children.Add(_slider); Grid.SetColumn(_slider, 1);
        Root = new Grid { RowSpacing = 4 };
        Root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        Root.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star), MinHeight = 56 });
        Root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        Root.Children.Add(_label);
        Root.Children.Add(body); Grid.SetRow(body, 1);
        Root.Children.Add(_entry); Grid.SetRow(_entry, 2);

        _entry.BeforeTextChanging += (_, e) =>
        {
            var digits = e.NewText.AsSpan();
            if (digits.EndsWith("%")) { digits = digits[..^1]; }
            e.Cancel = digits.Length > 3 || digits.ContainsAnyExceptInRange('0', '9');
        };
        _entry.GotFocus += (_, _) => _entry.SelectAll();
        _entry.LostFocus += (_, _) => FinishEntry(true);
        _entry.KeyDown += (_, e) =>
        {
            if (e.Key is not (VirtualKey.Enter or VirtualKey.Escape)) { return; }
            e.Handled = true;
            FinishEntry(e.Key == VirtualKey.Enter);
            _slider.Focus(FocusState.Keyboard);
        };
        _slider.DoubleTapped += (_, _) => _slider.Value = 100;
        _slider.ValueChanged += (_, e) =>
        {
            if (_showing) { return; }
            var value = (int)Math.Round(e.NewValue);
            if (_level == value) { return; }
            _level = value;
            UpdateValue();
            // Windows writes only enqueue a command. Follow the drag in real time.
            if (_windows) { _lastWindowsEdit = Environment.TickCount64; _ = _send(ChannelStrips.MixLevel(_level)); return; }
            _pending = true;
            _timer.Stop();
            _timer.Start();
        };
        _timer.Tick += async (_, _) =>
        {
            if (_sending) { return; }
            _timer.Stop();
            _pending = false;
            _sending = true;
            try { await _send(ChannelStrips.MixLevel(_level)); }
            finally { _sending = false; }
            if (_pending) { _timer.Start(); }
        };
        UpdateValue();
    }

    public bool Enabled
    {
        set { if (_slider.IsEnabled != value) { _slider.IsEnabled = _entry.IsEnabled = value; } }
    }

    /// <summary>The strip's name, for screen readers and tooltips.</summary>
    public void Rename(string name, string? tip = null)
    {
        if (_name == name && tip is null) { return; }
        _name = name;
        var label = $"{name}, {(_windows ? "Windows volume" : _monitor ? "your monitor" : "what others hear")}";
        AutomationProperties.SetName(_slider, label);
        AutomationProperties.SetName(_entry, $"{label}, percent from 0 to 100");
        ToolTipService.SetToolTip(_slider, tip is null ? $"{label} · Arrow keys adjust by 1% · Double-click for 100%" : $"{tip} Arrow keys adjust by 1%.");
        ToolTipService.SetToolTip(_entry, "Click to type 0 to 100, then Enter. Esc cancels.");
    }

    private void FinishEntry(bool commit)
    {
        var text = _entry.Text.Trim().TrimEnd('%');
        if (commit && int.TryParse(text, out int value) && value is >= 0 and <= 100) { _slider.Value = value; }
        _entry.Text = _level.ToString();
    }

    private void UpdateValue()
    {
        if (_shownLevel != _level)
        {
            _shownLevel = _level;
            _showing = true;
            try { _slider.Value = _level; }
            finally { _showing = false; }
        }
        if (_entry.FocusState == FocusState.Unfocused) { _entry.Text = _level.ToString(); }
        Meter();
    }

    /// <summary>The engine's level (0 to 1), unless the user is moving the fader or an edit waits.</summary>
    public void Show(float level)
    {
        if (_sending || _pending || _entry.FocusState != FocusState.Unfocused) { return; }
        if (_windows && Environment.TickCount64 - _lastWindowsEdit < 200) { return; }
        var value = (int)ChannelStrips.MixPercent(level);
        if (value == _level) { return; }
        _level = value;
        UpdateValue();
    }

    /// <summary>The strip's peak (linear): the meter shows what this mix gets of it.</summary>
    public void Peak(float peak)
    {
        _peak = peak;
        Meter();
    }

    /// <summary>The level this lane sends, 0 to 1, for the master meter.</summary>
    public double Sent => _peak * _level / 100.0;

    private void Meter()
    {
        var fraction = ChannelStrips.MeterFraction(_windows ? (float)_peak : (float)Sent);
        if (_meter.ScaleY != fraction) { _meter.ScaleY = fraction; }
    }
}
