using System.Numerics;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;

namespace MicChain.App;

/// <summary>
/// One sound on the soundboard: a pad in the grid views or a row in the list.
/// The whole face is a button that plays the sound; the corner button opens
/// its menu. A picture, when the sound has one, fills the pad behind a dark
/// scrim that keeps the name readable; while it plays an accent ring and a
/// progress bar show over everything.
/// </summary>
internal sealed class SoundPad : Grid
{
    private static readonly TimeSpan PressTime = TimeSpan.FromMilliseconds(90);
    private readonly SoundboardViewMode _mode;
    private readonly ElementTheme _theme;
    private readonly Border _picture;
    private readonly Border _scrim;
    private readonly Border _hover;
    private readonly Border _ring;
    private readonly Border _progress;
    private readonly ScaleTransform _progressScale = new() { ScaleX = 0 };
    private readonly TextBlock _name;
    private readonly TextBlock _detail;
    private readonly TextBlock? _duration;
    private readonly Border? _hotkey;
    private readonly Border _key;
    private readonly TextBlock _keyText;
    private readonly FontIcon _state;
    private readonly FontIcon? _placeholder;
    private readonly FrameworkElement _moreGlyph;
    private readonly Thickness _nameMargin;
    private bool _hasPicture;
    private bool _pointerOver;
    private bool _lifted;

    public SoundPad(SoundClip clip, int index, SoundboardViewMode mode, string? hotkey, ElementTheme theme = ElementTheme.Default)
    {
        Sound = clip;
        _mode = mode;
        _theme = theme;
        var list = mode == SoundboardViewMode.List;
        var radius = mode switch { SoundboardViewMode.Small => 8.0, SoundboardViewMode.Large => 14.0, SoundboardViewMode.List => 8.0, _ => 11.0 };
        var corners = new CornerRadius(radius);
        var inner = new CornerRadius(Math.Max(0, radius - 1));

        _picture = new Border { CornerRadius = list ? new(6) : inner, Visibility = Visibility.Collapsed, IsHitTestVisible = false };
        _scrim = new Border
        {
            CornerRadius = inner, Visibility = Visibility.Collapsed, IsHitTestVisible = false,
            Background = new LinearGradientBrush
            {
                StartPoint = new(0, 0), EndPoint = new(0, 1),
                GradientStops =
                {
                    new GradientStop { Color = Windows.UI.Color.FromArgb(0x00, 0, 0, 0), Offset = 0.25 },
                    new GradientStop { Color = Windows.UI.Color.FromArgb(0x70, 0, 0, 0), Offset = 0.6 },
                    new GradientStop { Color = Windows.UI.Color.FromArgb(0xD0, 0, 0, 0), Offset = 1 },
                },
            },
        };
        _hover = new Border { CornerRadius = inner, Opacity = 0, IsHitTestVisible = false, Background = ThemeBrush("SubtleFillColorSecondaryBrush", theme) };

        _name = TextStyles.Text(clip.Name, TextStyles.BodyStrong, wrap: !list);
        _name.MaxLines = mode == SoundboardViewMode.Small ? 2 : list ? 1 : 3;
        _name.TextTrimming = TextTrimming.CharacterEllipsis;
        if (mode == SoundboardViewMode.Small) { _name.FontSize = 13; _name.LineHeight = 16; }
        if (mode == SoundboardViewMode.Large) { _name.FontSize = 17; _name.LineHeight = 22; }
        _detail = TextStyles.Text(Detail(clip, mode), TextStyles.SecondaryCaption);
        _detail.VerticalAlignment = VerticalAlignment.Center;
        _state = new FontIcon { Glyph = "\uE768", FontSize = list ? 14 : mode == SoundboardViewMode.Small ? 13 : 16, Style = TextStyles.Get("EffectIconStyle"), VerticalAlignment = VerticalAlignment.Center };
        _keyText = TextStyles.Text("", TextStyles.SecondaryCaption);
        _keyText.FontSize = 11;
        _keyText.HorizontalAlignment = HorizontalAlignment.Center;
        _keyText.VerticalAlignment = VerticalAlignment.Center;
        _key = new Border
        {
            CornerRadius = new(4), Padding = new(5, 0, 5, 1), MinWidth = 18, VerticalAlignment = VerticalAlignment.Center,
            Background = ThemeBrush("SegmentTrackBrush", theme), Child = _keyText,
        };
        _moreGlyph = new FontIcon { Glyph = "\uE712", FontSize = 14 };

        var face = new Grid();
        face.Children.Add(_picture);
        face.Children.Add(_scrim);
        face.Children.Add(_hover);
        if (list)
        {
            // Thumb, name over detail, hotkey, length, play state; room on the right for the menu button.
            var row = new Grid { ColumnSpacing = 12, Padding = new(8, 6, 44, 6) };
            row.ColumnDefinitions.Add(new() { Width = new(40) });
            row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            face.Children.Remove(_picture);
            _placeholder = new FontIcon { Glyph = "\uE8D6", FontSize = 16, Style = TextStyles.Get("TertiaryIconStyle") };
            var thumb = new Grid
            {
                Width = 40, Height = 40, CornerRadius = new(6), VerticalAlignment = VerticalAlignment.Center,
                Background = ThemeBrush("SegmentTrackBrush", theme), Children = { _placeholder, _picture },
            };
            row.Children.Add(thumb);
            // The number key sits before the name, the detail under it.
            var title = new Grid();
            _key.Margin = new(0, 0, 6, 0);
            title.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            title.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            title.Children.Add(_key);
            title.Children.Add(_name); SetColumn(_name, 1);
            var text = new StackPanel { VerticalAlignment = VerticalAlignment.Center, Spacing = 1 };
            text.Children.Add(title);
            text.Children.Add(_detail);
            row.Children.Add(text); SetColumn(text, 1);
            if (hotkey is { Length: > 0 })
            {
                var hotkeyText = TextStyles.Text(hotkey, TextStyles.SecondaryCaption);
                hotkeyText.FontSize = 11;
                _hotkey = new Border
                {
                    CornerRadius = new(4), Padding = new(6, 1, 6, 2), VerticalAlignment = VerticalAlignment.Center,
                    Background = ThemeBrush("SegmentTrackBrush", theme),
                    Child = hotkeyText,
                };
                ToolTipService.SetToolTip(_hotkey, $"Plays from any app with {hotkey}");
                row.Children.Add(_hotkey); SetColumn(_hotkey, 2);
            }
            _duration = TextStyles.Text(SoundboardView.Time(clip.LengthMs), TextStyles.SecondaryCaption);
            _duration.VerticalAlignment = VerticalAlignment.Center;
            _duration.MinWidth = 44;
            _duration.TextAlignment = TextAlignment.Right;
            row.Children.Add(_duration); SetColumn(_duration, 3);
            row.Children.Add(_state); SetColumn(_state, 4);
            face.Children.Add(row);
        }
        else
        {
            var padding = mode switch { SoundboardViewMode.Small => new Thickness(10, 9, 9, 9), SoundboardViewMode.Large => new Thickness(16, 14, 14, 16), _ => new Thickness(13, 11, 11, 12) };
            var body = new Grid { RowSpacing = mode == SoundboardViewMode.Small ? 3 : 6, Padding = padding };
            body.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
            body.RowDefinitions.Add(new() { Height = GridLength.Auto });
            body.RowDefinitions.Add(new() { Height = GridLength.Auto });
            // The name at the top, clear of the corner's menu button; on a
            // picture it moves down onto the scrim (see SetPicture).
            _nameMargin = new(0, 0, mode == SoundboardViewMode.Small ? 22 : 28, 0);
            _name.Margin = _nameMargin;
            body.Children.Add(_name);
            var bottom = new Grid { ColumnSpacing = 6 };
            bottom.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            bottom.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            bottom.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            bottom.Children.Add(_key);
            bottom.Children.Add(_detail); SetColumn(_detail, 1);
            bottom.Children.Add(_state); SetColumn(_state, 2);
            body.Children.Add(bottom); SetRow(bottom, 2);
            face.Children.Add(body);
        }

        Main = new Button
        {
            HorizontalAlignment = HorizontalAlignment.Stretch, VerticalAlignment = VerticalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Stretch, VerticalContentAlignment = VerticalAlignment.Stretch,
            Padding = new(0), CornerRadius = corners, Content = face,
            // A touch held on the pad picks it up to move; the corner button has the menu.
            IsHoldingEnabled = false,
        };
        More = new Button
        {
            Style = TextStyles.Get("QuietButtonStyle"),
            Width = list ? 32 : mode == SoundboardViewMode.Small ? 24 : 28, Height = list ? 32 : mode == SoundboardViewMode.Small ? 24 : 28,
            Margin = list ? new(0, 0, 8, 0) : mode == SoundboardViewMode.Small ? new(0, 4, 4, 0) : new(0, 6, 6, 0),
            HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = list ? VerticalAlignment.Center : VerticalAlignment.Top,
            Content = _moreGlyph, CornerRadius = new(list ? 6 : 7),
        };
        _ring = new Border
        {
            CornerRadius = corners, BorderThickness = new(2), Opacity = 0, IsHitTestVisible = false,
            BorderBrush = ThemeBrush("AccentFillColorDefaultBrush", theme),
        };
        _progress = new Border
        {
            Height = 3, CornerRadius = new(2), VerticalAlignment = VerticalAlignment.Bottom,
            Margin = list ? new(60, 0, 12, 3) : mode == SoundboardViewMode.Small ? new(10, 0, 10, 4) : new(14, 0, 14, 5),
            Background = ThemeBrush("AccentFillColorDefaultBrush", theme),
            RenderTransform = _progressScale, RenderTransformOrigin = new(0, 0.5), Opacity = 0, IsHitTestVisible = false,
        };
        Children.Add(Main);
        Children.Add(_ring);
        Children.Add(_progress);
        Children.Add(More);

        if (Motion.Enabled)
        {
            ScaleTransition = new Vector3Transition { Duration = PressTime };
            _hover.OpacityTransition = new ScalarTransition { Duration = Motion.Fast };
            _ring.OpacityTransition = new ScalarTransition { Duration = Motion.Fast };
        }
        SizeChanged += (_, e) => CenterPoint = new Vector3((float)e.NewSize.Width / 2, (float)e.NewSize.Height / 2, 0);
        Main.PointerEntered += (_, _) => { _pointerOver = true; ShowHover(); };
        Main.PointerExited += (_, _) => { _pointerOver = false; ShowHover(); Press(false); };
        Main.AddHandler(PointerPressedEvent, new PointerEventHandler((_, e) =>
        {
            if (e.GetCurrentPoint(Main).Properties.IsLeftButtonPressed || e.Pointer.PointerDeviceType != Microsoft.UI.Input.PointerDeviceType.Mouse) { Press(true); }
        }), true);
        Main.AddHandler(PointerReleasedEvent, new PointerEventHandler((_, _) => Press(false)), true);
        Main.AddHandler(PointerCanceledEvent, new PointerEventHandler((_, _) => Press(false)), true);
        Main.AddHandler(PointerCaptureLostEvent, new PointerEventHandler((_, _) => Press(false)), true);
        SetIndex(index, hotkey);
    }

    public SoundClip Sound { get; }
    public Button Main { get; }
    public Button More { get; }
    public bool Playing { get; private set; }

    /// <summary>Presses that start on the menu button open the menu; they never pick the pad up.</summary>
    public bool CanStartDrag(object? source)
    {
        for (var node = source as DependencyObject; node is not null && !ReferenceEquals(node, this); node = VisualTreeHelper.GetParent(node))
        {
            if (ReferenceEquals(node, More)) { return false; }
        }
        return true;
    }

    /// <summary>The pad's place: its number key (1 to 9), its name for screen readers and its tooltip.</summary>
    public void SetIndex(int index, string? hotkey)
    {
        _key.Visibility = index < 9 ? Visibility.Visible : Visibility.Collapsed;
        _keyText.Text = (index + 1).ToString();
        var keys = new List<string>();
        if (index < 9) { keys.Add((index + 1).ToString()); }
        if (hotkey is { Length: > 0 }) { keys.Add(hotkey); }
        var tip = $"Play {Sound.Name}" + (keys.Count > 0 ? $" ({string.Join(", ", keys)})" : string.Empty);
        ToolTipService.SetToolTip(Main, tip + "\nHold or drag to move it");
        AutomationProperties.SetName(Main, $"Play {Sound.Name}");
        AutomationProperties.SetHelpText(Main, $"Sound {index + 1}. Ctrl+Shift+arrow keys move it.");
        AutomationProperties.SetPositionInSet(Main, index + 1);
        AutomationProperties.SetName(More, $"More for {Sound.Name}");
        ToolTipService.SetToolTip(More, "Trim, picture, hotkey and more");
    }

    public void SetCount(int count)
    {
        AutomationProperties.SetSizeOfSet(Main, count);
    }

    /// <summary>Shows a decoded picture, or none.</summary>
    public void SetPicture(ImageSource? source)
    {
        _hasPicture = source is not null;
        _picture.Background = source is null ? null : new ImageBrush { ImageSource = source, Stretch = Stretch.UniformToFill };
        _picture.Visibility = _hasPicture ? Visibility.Visible : Visibility.Collapsed;
        if (_placeholder is not null) { _placeholder.Visibility = _hasPicture ? Visibility.Collapsed : Visibility.Visible; }
        if (_mode == SoundboardViewMode.List) { return; }
        // Over a picture the name sits low, white on the scrim, whatever the theme.
        _scrim.Visibility = _picture.Visibility;
        SetRow(_name, _hasPicture ? 1 : 0);
        _name.VerticalAlignment = _hasPicture ? VerticalAlignment.Bottom : VerticalAlignment.Top;
        _name.Margin = _hasPicture ? new Thickness(0) : _nameMargin;
        if (_hasPicture)
        {
            var white = new SolidColorBrush(Microsoft.UI.Colors.White);
            _name.Foreground = white;
            _detail.Foreground = new SolidColorBrush(Windows.UI.Color.FromArgb(0xD8, 0xFF, 0xFF, 0xFF));
            _state.Foreground = white;
            _key.Background = new SolidColorBrush(Windows.UI.Color.FromArgb(0x66, 0, 0, 0));
            _keyText.Foreground = new SolidColorBrush(Windows.UI.Color.FromArgb(0xE0, 0xFF, 0xFF, 0xFF));
            // The menu button gets a dark chip so it shows on a bright picture.
            More.Background = new SolidColorBrush(Windows.UI.Color.FromArgb(0x70, 0, 0, 0));
            More.Foreground = white;
        }
        else
        {
            _name.ClearValue(TextBlock.ForegroundProperty);
            _detail.ClearValue(TextBlock.ForegroundProperty);
            _state.ClearValue(IconElement.ForegroundProperty);
            _key.Background = ThemeBrush("SegmentTrackBrush", _theme);
            _keyText.ClearValue(TextBlock.ForegroundProperty);
            More.ClearValue(Control.BackgroundProperty);
            More.ClearValue(Control.ForegroundProperty);
        }
    }

    public void SetPlaying(bool playing, double progress)
    {
        _progressScale.ScaleX = playing ? Math.Clamp(progress, 0, 1) : 0;
        _progress.Opacity = playing ? 1 : 0;
        if (playing == Playing) { return; }
        Playing = playing;
        _ring.Opacity = playing ? 1 : 0;
        _state.Glyph = playing ? "\uE71A" : "\uE768";
        AutomationProperties.SetItemStatus(Main, playing ? "Playing" : string.Empty);
    }

    /// <summary>Picked up to move: a little larger and outlined until it is dropped.</summary>
    public void SetLifted(bool lifted)
    {
        _lifted = lifted;
        var zoom = _mode == SoundboardViewMode.List ? 1.01f : 1.03f;
        Scale = lifted ? new Vector3(zoom, zoom, 1) : Vector3.One;
        _ring.Opacity = lifted || Playing ? 1 : 0;
        Opacity = lifted ? 0.94 : 1;
        ShowHover();
    }

    private void Press(bool down)
    {
        if (_lifted || !Motion.Enabled) { return; }
        var press = _mode == SoundboardViewMode.List ? 0.99f : 0.97f;
        Scale = down ? new Vector3(press, press, 1) : Vector3.One;
    }

    private void ShowHover() => _hover.Opacity = _pointerOver && !_lifted ? 1 : 0;

    internal static string Detail(SoundClip clip, SoundboardViewMode mode)
    {
        if (mode == SoundboardViewMode.List)
        {
            var parts = new List<string>();
            if (clip.Trimmed) { parts.Add("trimmed"); }
            if (Math.Abs(clip.Volume - 1) > 0.001) { parts.Add($"{SoundboardView.Decibels(clip.Volume):+0.#;-0.#;0} dB"); }
            return parts.Count == 0 ? "Full length" : string.Join(" · ", parts);
        }
        var text = SoundboardView.Time(clip.LengthMs);
        if (mode == SoundboardViewMode.Small) { return text; }
        if (clip.Trimmed) { text += " · trimmed"; }
        if (Math.Abs(clip.Volume - 1) > 0.001) { text += $" · {SoundboardView.Decibels(clip.Volume):+0.#;-0.#;0} dB"; }
        return text;
    }

    internal static Brush ThemeBrush(string key, ElementTheme theme)
    {
        var name = theme == ElementTheme.Light ? "Light" : "Default";
        if (FindIn(Application.Current.Resources, name, key) is Brush found) { return found; }
        return (Brush)Application.Current.Resources[key];
    }

    private static object? FindIn(ResourceDictionary dictionary, string theme, string key)
    {
        if (dictionary.ThemeDictionaries.TryGetValue(theme, out var entry) && entry is ResourceDictionary themed && themed.TryGetValue(key, out var value)) { return value; }
        foreach (var merged in dictionary.MergedDictionaries)
        {
            if (FindIn(merged, theme, key) is { } found) { return found; }
        }
        return null;
    }
}
