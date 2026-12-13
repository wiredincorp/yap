using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Media;
using Windows.System;

namespace MicChain.App;

/// <summary>One physical control, two independent levels. A queued edit always
/// belongs to the mix that was selected when the edit was made.</summary>
internal sealed class MixerFader
{
    private readonly Slider _slider = new()
    {
        Style = TextStyles.Get("MixerFaderStyle"), Orientation = Orientation.Vertical,
        Minimum = 0, Maximum = 100, StepFrequency = 1, SmallChange = 1, LargeChange = 10,
        IsThumbToolTipEnabled = false,
    };
    private readonly TextBox _entry = new()
    {
        Width = 54, MinWidth = 0, Padding = new(1, 4, 1, 4), TextAlignment = TextAlignment.Center,
        MaxLength = 4, FontWeight = Microsoft.UI.Text.FontWeights.SemiBold,
    };
    private readonly Button _mute;
    private readonly TextBlock _label = TextStyles.Text("", TextStyles.BodyStrong);
    private readonly ScaleTransform _meter = new() { ScaleY = 0 };
    private readonly Border _track = new() { Style = TextStyles.Get("AmountTrackStyle"), Width = 8, Margin = new(0, 18, 5, 18) };
    private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromMilliseconds(120) };
    private readonly Func<double?, double?, Task> _send;
    private readonly int[] _levels = [100, 100], _restore = [100, 100];
    private readonly bool[] _pending = new bool[2];
    private int _target;
    private bool _showing, _sending;
    public Border Root { get; }
    public Slider Slider => _slider;
    public bool Enabled
    {
        set
        {
            if (_slider.IsEnabled == value) { return; }
            _slider.IsEnabled = _entry.IsEnabled = _mute.IsEnabled = value;
            _minus.IsEnabled = _plus.IsEnabled = value;
        }
    }
    private readonly RepeatButton _minus, _plus;

    public MixerFader(string id, string name, string glyph, Func<double?, double?, Task> send, Action options)
    {
        _send = send;
        AutomationProperties.SetAutomationId(_slider, "Fader-" + id);
        AutomationProperties.SetAutomationId(_entry, "Exact-" + id);
        ToolTipService.SetToolTip(_entry, "Type 0 to 100 and press Enter. Escape cancels.");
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
        RepeatButton Step(int delta)
        {
            var button = new RepeatButton
            {
                Content = delta > 0 ? "+" : "−", Width = 24, Height = 32, Padding = new(0),
                Delay = 400, Interval = 85, Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent),
                BorderThickness = new(0), FontSize = 17,
            };
            var tip = $"{(delta > 0 ? "Raise" : "Lower")} {name} by 1%";
            AutomationProperties.SetName(button, tip);
            AutomationProperties.SetAutomationId(button, (delta > 0 ? "Raise-" : "Lower-") + id);
            ToolTipService.SetToolTip(button, tip);
            button.Click += (_, _) => { FinishEntry(true); _slider.Value = Math.Clamp(_slider.Value + delta, 0, 100); };
            return button;
        }
        _minus = Step(-1);
        _plus = Step(1);
        var controls = new StackPanel
        {
            Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Center,
            Children = { _minus, _entry, _plus },
        };
        _mute = new Button { Width = 36, Height = 32, Padding = new(0), Content = new FontIcon { FontSize = 15 } };
        AutomationProperties.SetAutomationId(_mute, "Silence-" + id);
        _mute.Click += (_, _) => { FinishEntry(true); _slider.Value = _slider.Value > 0 ? 0 : _restore[_target]; };
        var more = new Button { Width = 36, Height = 32, Padding = new(0), Content = new FontIcon { Glyph = "\uE712", FontSize = 16 } };
        AutomationProperties.SetAutomationId(more, "SourceOptions-" + id);
        AutomationProperties.SetName(more, $"{name} options");
        ToolTipService.SetToolTip(more, $"{name} options");
        more.Click += (_, _) => options();
        _track.Child = new Border
        {
            Style = TextStyles.Get("AmountFillStyle"), RenderTransformOrigin = new(0.5, 1), RenderTransform = _meter,
        };
        var scale = new Grid { Width = 28, Margin = new(0, 18, 6, 18) };
        for (int i = 0; i < 8; i++) { scale.RowDefinitions.Add(new()); }
        var ticks = new Grid { Margin = new(0, 17, 0, 17), IsHitTestVisible = false };
        for (int i = 0; i <= 20; i++)
        {
            ticks.RowDefinitions.Add(new() { Height = i == 0 ? new GridLength(1) : new GridLength(1, GridUnitType.Star) });
            var tick = new Border { Style = TextStyles.Get("AmountTrackStyle"), Width = i % 5 == 0 ? 46 : 25, Height = 1, VerticalAlignment = VerticalAlignment.Bottom };
            ticks.Children.Add(tick); Grid.SetRow(tick, i);
            if (i % 5 != 0) { continue; }
            var mark = TextStyles.Text((100 - i * 5).ToString(), TextStyles.SecondaryCaption);
            mark.TextAlignment = TextAlignment.Right;
            mark.FontSize = 11;
            mark.VerticalAlignment = i == 0 ? VerticalAlignment.Top : i == 20 ? VerticalAlignment.Bottom : VerticalAlignment.Center;
            if (i == 0) { mark.Margin = new(0, -8, 0, 0); }
            if (i == 20) { mark.Margin = new(0, 0, 0, -8); }
            scale.Children.Add(mark);
            Grid.SetRow(mark, Math.Clamp(i / 5 * 2 - 1, 0, 7));
            Grid.SetRowSpan(mark, i is 0 or 20 ? 1 : 2);
        }
        var fader = new StackPanel
        {
            Height = 242, Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Center,
            Children = { scale, _track, new Grid { Children = { ticks, _slider } } },
        };
        _label.TextAlignment = TextAlignment.Center;
        _label.Margin = new(3, 0, 3, 0);
        var badge = new Border
        {
            Style = TextStyles.Get("AmountTrackStyle"), Width = 34, Height = 34, CornerRadius = new(10),
            Child = new FontIcon { Glyph = glyph, FontSize = 20, Style = TextStyles.Get("EffectIconStyle") },
        };
        var stack = new StackPanel
        {
            Spacing = 6,
            Children =
            {
                badge,
                _label, fader, controls,
                new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Center, Spacing = 6, Children = { _mute, more } },
            },
        };
        Root = TextStyles.Card(stack);
        Root.Padding = new(0, 15, 0, 12);
        Root.SizeChanged += (_, e) =>
        {
            scale.Visibility = e.NewSize.Width < 128 ? Visibility.Collapsed : Visibility.Visible;
            fader.Height = e.NewSize.Width < 150 ? 184 : 270;
        };
        _slider.ValueChanged += (_, e) =>
        {
            if (_showing) { return; }
            var value = (int)Math.Round(e.NewValue);
            if (_levels[_target] == value) { return; }
            _levels[_target] = value;
            if (value > 0) { _restore[_target] = value; }
            UpdateValue();
            _pending[_target] = true;
            _timer.Stop();
            _timer.Start();
        };
        _timer.Tick += async (_, _) =>
        {
            if (_sending) { return; }
            _timer.Stop();
            double? stream = _pending[0] ? ChannelStrips.MixLevel(_levels[0]) : null;
            double? monitor = _pending[1] ? ChannelStrips.MixLevel(_levels[1]) : null;
            _pending[0] = _pending[1] = false;
            _sending = true;
            try { await _send(stream, monitor); }
            finally { _sending = false; }
        };
        Rename(name);
        UpdateValue();
    }

    public void Rename(string name)
    {
        if (_label.Text == name) { return; }
        _label.Text = name;
        ToolTipService.SetToolTip(_label, name);
        UpdateNames();
    }

    private void FinishEntry(bool commit)
    {
        var text = _entry.Text.Trim().TrimEnd('%');
        if (commit && int.TryParse(text, out int value) && value is >= 0 and <= 100) { _slider.Value = value; }
        _entry.Text = $"{_levels[_target]}%";
    }

    public void SelectMix(bool monitor)
    {
        if (monitor == (_target == 1)) { return; }
        FinishEntry(true);
        _target = monitor ? 1 : 0;
        // A style, not a looked-up brush, so the color follows yap's own theme.
        _slider.Style = TextStyles.Get(monitor ? "MonitorFaderStyle" : "MixerFaderStyle");
        UpdateNames();
        UpdateValue();
    }

    private void UpdateNames()
    {
        var label = $"{_label.Text} in {(_target == 0 ? "the stream" : "what you hear")}";
        AutomationProperties.SetName(_slider, label);
        AutomationProperties.SetName(_entry, $"{label} percentage, 0 to 100");
        ToolTipService.SetToolTip(_slider, $"{label} · Arrow keys adjust by 1%");
    }

    private void UpdateValue()
    {
        var value = _levels[_target];
        _showing = true;
        try { _slider.Value = value; }
        finally { _showing = false; }
        _entry.Text = $"{value}%";
        ((FontIcon)_mute.Content).Glyph = value > 0 ? "\uE767" : "\uE74F";
        var tip = $"{(value > 0 ? "Silence" : "Restore")} {_label.Text} for {(_target == 0 ? "listeners" : "my monitor")}";
        ToolTipService.SetToolTip(_mute, tip);
        AutomationProperties.SetName(_mute, tip);
    }

    public void Show(float stream, float monitor)
    {
        if (_sending) { return; }
        for (int i = 0; i < 2; i++)
        {
            if (_pending[i] || (i == _target && _entry.FocusState != FocusState.Unfocused)) { continue; }
            var value = (int)ChannelStrips.MixPercent(i == 0 ? stream : monitor);
            if (value == _levels[i]) { continue; }
            _levels[i] = value;
            if (value > 0) { _restore[i] = value; }
            if (i == _target) { UpdateValue(); }
        }
    }

    public void Peak(float peak)
    {
        var fraction = ChannelStrips.MeterFraction(peak);
        if (_meter.ScaleY != fraction) { _meter.ScaleY = fraction; }
    }
}
