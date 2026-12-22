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
    private readonly Grid? _thumb;
    private readonly PadColor? _color;
    private readonly bool _highContrast;
    private bool _pointerOver;
    private bool _lifted;

    internal static Windows.UI.Color Rgb(int rgb) =>
        Windows.UI.Color.FromArgb(255, (byte)(rgb >> 16), (byte)(rgb >> 8), (byte)rgb);

    public SoundPad(SoundClip clip, int index, SoundboardViewMode mode, string? hotkey, ElementTheme theme = ElementTheme.Default, bool highContrast = false)
    {
        Sound = clip;
        _mode = mode;
        _theme = theme;
        _highContrast = highContrast;
        _color = highContrast ? null : PadColor.Find(clip.Color);
        var list = mode == SoundboardViewMode.List;
        var small = mode == SoundboardViewMode.Small;
        var corners = new CornerRadius(8);
        var menuSize = list ? 32 : small ? 24 : 28;
        var padding = mode switch { SoundboardViewMode.Small => new Thickness(9, 8, 5, 5), SoundboardViewMode.Large => new Thickness(16, 14, 10, 10), _ => new Thickness(13, 10, 8, 8) };

        _picture = new Border { CornerRadius = list ? new(6) : corners, Visibility = Visibility.Collapsed, IsHitTestVisible = false };
        _scrim = new Border
        {
            CornerRadius = corners, Visibility = Visibility.Collapsed, IsHitTestVisible = false,
            Background = new LinearGradientBrush
            {
                StartPoint = new(0, 0), EndPoint = new(0, 1),
                GradientStops =
                {
                    new GradientStop { Color = Windows.UI.Color.FromArgb(0x99, 0, 0, 0), Offset = 0.0 },
                    new GradientStop { Color = Windows.UI.Color.FromArgb(0xA8, 0, 0, 0), Offset = 0.55 },
                    new GradientStop { Color = _color is null ? Windows.UI.Color.FromArgb(0xD0, 0, 0, 0) : Rgb(_color.Fill), Offset = 1 },
                },
            },
        };
        _hover = new Border { CornerRadius = corners, Opacity = 0, IsHitTestVisible = false, Background = ThemeBrush("SubtleFillColorSecondaryBrush", theme) };

        _name = TextStyles.Text(clip.Name, TextStyles.BodyStrong, wrap: !list);
        _name.MaxLines = list ? 1 : 3;
        _name.TextTrimming = TextTrimming.CharacterEllipsis;
        if (small) { _name.FontSize = 13; _name.LineHeight = 17; }
        else if (mode == SoundboardViewMode.Large) { _name.FontSize = 17; _name.LineHeight = 22; }
        else if (!list) { _name.LineHeight = 19; }
        _detail = TextStyles.Text(Detail(clip, mode), TextStyles.SecondaryCaption);
        if (small) { _detail.FontSize = 11; }
        _detail.VerticalAlignment = VerticalAlignment.Center;
        _state = new FontIcon { Glyph = "\uE768", FontSize = list ? 14 : mode == SoundboardViewMode.Small ? 13 : 16, Style = TextStyles.Get("EffectIconStyle"), VerticalAlignment = VerticalAlignment.Center };
        _keyText = TextStyles.Text("", TextStyles.SecondaryCaption);
        _keyText.FontSize = 11;
        _keyText.HorizontalAlignment = HorizontalAlignment.Center;
        _keyText.VerticalAlignment = VerticalAlignment.Center;
        _key = new Border
        {
            CornerRadius = new(4), Padding = small ? new(4, 0, 4, 1) : new(5, 0, 5, 1), MinWidth = small ? 16 : 18, VerticalAlignment = VerticalAlignment.Center,
            Background = ThemeBrush("SegmentTrackBrush", theme), Child = _keyText,
        };
        // Keep the fill inside the button so its pointer states never replace the pad color.
        var face = new Grid { CornerRadius = corners };
        if (!highContrast)
        {
            face.Background = _color is { } color ? new SolidColorBrush(Rgb(color.Fill)) : ThemeBrush("ButtonBackground", theme);
        }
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
            _thumb = new Grid
            {
                Width = 40, Height = 40, CornerRadius = new(6), VerticalAlignment = VerticalAlignment.Center,
                Background = ThemeBrush("SegmentTrackBrush", theme), Children = { _placeholder, _picture },
            };
            row.Children.Add(_thumb);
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
            var body = new Grid { RowSpacing = 4, Padding = padding };
            body.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
            body.RowDefinitions.Add(new() { Height = new(menuSize) });
            // Keep the menu in the footer so every title line has the full pad width.
            _name.Margin = new(0, 0, padding.Left - padding.Right, 0);
            body.Children.Add(_name);
            var bottom = new Grid { ColumnSpacing = small ? 3 : 6, Margin = new(0, 0, menuSize + (small ? 2 : 4), 0) };
            bottom.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            bottom.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            bottom.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            bottom.Children.Add(_key);
            bottom.Children.Add(_detail); SetColumn(_detail, 1);
            bottom.Children.Add(_state); SetColumn(_state, 2);
            body.Children.Add(bottom); SetRow(bottom, 1);
            face.Children.Add(body);
        }

        Main = new Button
        {
            HorizontalAlignment = HorizontalAlignment.Stretch, VerticalAlignment = VerticalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Stretch, VerticalContentAlignment = VerticalAlignment.Stretch,
            Padding = new(0), BorderThickness = new(highContrast ? 1 : 0), CornerRadius = corners, Content = face,
            // A touch held on the pad picks it up to move; the corner button has the menu.
            IsHoldingEnabled = false,
        };
        More = new Button
        {
            Style = TextStyles.Get("QuietButtonStyle"),
            Width = menuSize, Height = menuSize, BorderThickness = new(highContrast ? 1 : 0),
            Margin = list ? new(0, 0, 8, 0) : new(0, 0, padding.Right, padding.Bottom),
            HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = list ? VerticalAlignment.Center : VerticalAlignment.Bottom,
            Content = new FontIcon { Glyph = "\uE712", FontSize = 14 }, CornerRadius = corners,
        };
        _ring = new Border
        {
            CornerRadius = corners, BorderThickness = new(2), Opacity = 0, IsHitTestVisible = false,
            BorderBrush = ThemeBrush("AccentFillColorDefaultBrush", theme),
        };
        _progress = new Border
        {
            Height = 3, CornerRadius = new(2), VerticalAlignment = VerticalAlignment.Bottom,
            Margin = list ? new(60, 0, 12, 3) : new(10, 0, 10, 2),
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
        SetPicture(null);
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
        var color = Sound.Color is { } name ? $"{name} pad. " : string.Empty;
        ToolTipService.SetToolTip(Main, tip + $"\n{color}Hold or drag to move it");
        AutomationProperties.SetName(Main, $"Play {Sound.Name}");
        AutomationProperties.SetHelpText(Main, $"{color}Sound {index + 1}. Ctrl+Shift+arrow keys move it.");
        AutomationProperties.SetPositionInSet(Main, index + 1);
        AutomationProperties.SetName(More, $"More for {Sound.Name}");
        ToolTipService.SetToolTip(More, "Color, picture, trim, hotkey and more");
    }

    public void SetCount(int count)
    {
        AutomationProperties.SetSizeOfSet(Main, count);
    }

    /// <summary>Shows a decoded picture, or none.</summary>
    public void SetPicture(ImageSource? source)
    {
        _picture.Background = source is null ? null : new ImageBrush { ImageSource = source, Stretch = Stretch.UniformToFill };
        _picture.Visibility = source is not null ? Visibility.Visible : Visibility.Collapsed;
        if (_placeholder is not null)
        {
            _placeholder.Visibility = source is not null ? Visibility.Collapsed : Visibility.Visible;
        }
        else
        {
            _scrim.Visibility = _picture.Visibility;
            _name.VerticalAlignment = source is not null ? VerticalAlignment.Bottom : VerticalAlignment.Top;
        }
        var darkFace = _color is not null || (source is not null && _mode != SoundboardViewMode.List);
        if (!darkFace)
        {
            _name.ClearValue(TextBlock.ForegroundProperty);
            _detail.ClearValue(TextBlock.ForegroundProperty);
            _state.ClearValue(IconElement.ForegroundProperty);
            _key.Background = ThemeBrush("SegmentTrackBrush", _theme);
            _keyText.ClearValue(TextBlock.ForegroundProperty);
            if (_duration is not null) { _duration.ClearValue(TextBlock.ForegroundProperty); }
            if (_placeholder is not null) { _placeholder.ClearValue(IconElement.ForegroundProperty); }
            if (_thumb is not null) { _thumb.Background = ThemeBrush("SegmentTrackBrush", _theme); }
            if (_hotkey?.Child is TextBlock normalHotkey)
            {
                _hotkey.Background = ThemeBrush("SegmentTrackBrush", _theme);
                normalHotkey.ClearValue(TextBlock.ForegroundProperty);
            }
            More.ClearValue(Control.BackgroundProperty);
            More.ClearValue(Control.ForegroundProperty);
            More.Resources.Remove("SegmentHoverBrush");
            More.Resources.Remove("SegmentPressedBrush");
            More.Resources.Remove("ButtonBackgroundPointerOver");
            More.Resources.Remove("ButtonBackgroundPressed");
            More.Resources.Remove("ButtonForegroundPointerOver");
            More.Resources.Remove("ButtonForegroundPressed");
            _hover.Background = ThemeBrush("SubtleFillColorSecondaryBrush", _theme);
            _ring.BorderBrush = _progress.Background = ThemeBrush("AccentFillColorDefaultBrush", _theme);
            return;
        }

        var white = new SolidColorBrush(Microsoft.UI.Colors.White);
        var chip = new SolidColorBrush(Windows.UI.Color.FromArgb(0x40, 0, 0, 0));
        _hover.Background = new SolidColorBrush(Windows.UI.Color.FromArgb(0x18, 0, 0, 0));
        _name.Foreground = _detail.Foreground = _keyText.Foreground = More.Foreground = white;
        _key.Background = chip;
        if (!_highContrast || source is not null)
        {
            More.Background = source is not null ? chip : new SolidColorBrush(Microsoft.UI.Colors.Transparent);
            More.Resources["SegmentHoverBrush"] = new SolidColorBrush(Windows.UI.Color.FromArgb(0x40, 0, 0, 0));
            More.Resources["SegmentPressedBrush"] = new SolidColorBrush(Windows.UI.Color.FromArgb(0x66, 0, 0, 0));
            More.Resources["ButtonBackgroundPointerOver"] = new SolidColorBrush(Windows.UI.Color.FromArgb(0x66, 0, 0, 0));
            More.Resources["ButtonBackgroundPressed"] = new SolidColorBrush(Windows.UI.Color.FromArgb(0x88, 0, 0, 0));
            More.Resources["ButtonForegroundPointerOver"] = white;
            More.Resources["ButtonForegroundPressed"] = white;
        }
        if (_duration is not null) { _duration.Foreground = white; }
        if (_placeholder is not null) { _placeholder.Foreground = white; }
        if (_thumb is not null) { _thumb.Background = chip; }
        if (_hotkey?.Child is TextBlock hotkey) { _hotkey.Background = chip; hotkey.Foreground = white; }
        _state.Foreground = _ring.BorderBrush = _progress.Background = new SolidColorBrush(Rgb(0xA6FF00));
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
