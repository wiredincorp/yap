using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;

namespace MicChain.App;

/// <summary>
/// A few choices side by side, one selected: what a dropdown with two to five
/// options becomes, so every option is visible without opening anything.
/// <see cref="Options"/> lists them separated by "|". With <see cref="Swatches"/>
/// (colours in the same order, "" for none) each option is a colour dot instead
/// of a word. It reports selection the way a ComboBox does, so code that reads
/// <see cref="SelectedIndex"/> or <see cref="SelectedItem"/> works unchanged.
/// UI Automation sees a group (with this control's AutomationId) of radio
/// buttons named after the options.
/// </summary>
public sealed class SegmentedChoice : UserControl
{
    private readonly Grid _segments = new() { ColumnSpacing = 2 };
    private readonly Border _track;
    private readonly List<RadioButton> _buttons = [];
    private readonly string _group = $"Segmented{Guid.NewGuid():N}";
    private string[] _items = [];
    private string[]? _swatches;
    private int _selectedIndex = -1;
    private bool _stretch;
    private bool _setting;

    public event SelectionChangedEventHandler? SelectionChanged;

    public SegmentedChoice()
    {
        _track = new Border
        {
            Padding = new(2), CornerRadius = new(8),
            Background = ThemeBrush("SegmentTrackBrush", ElementTheme.Default),
            Child = _segments,
        };
        Content = _track;
        HorizontalAlignment = HorizontalAlignment.Left;
        IsTabStop = false;
        ActualThemeChanged += (_, _) => _track.Background = ThemeBrush("SegmentTrackBrush", ActualTheme);
        Loaded += (_, _) => _track.Background = ThemeBrush("SegmentTrackBrush", ActualTheme);
    }

    /// <summary>
    /// A brush from App.xaml's theme dictionaries for this control's own theme.
    /// A plain lookup in the application's resources answers for Windows' theme,
    /// which is not yap's when the user picks Dark or Light in Settings.
    /// </summary>
    private static Brush ThemeBrush(string key, ElementTheme theme)
    {
        var resources = Application.Current.Resources;
        var highContrast = false;
        try { highContrast = new Windows.UI.ViewManagement.AccessibilitySettings().HighContrast; }
        catch (System.Runtime.InteropServices.COMException) { }
        var dictionary = highContrast ? "HighContrast" : theme == ElementTheme.Light ? "Light" : theme == ElementTheme.Dark ? "Default" : null;
        if (dictionary is not null && resources.ThemeDictionaries.TryGetValue(dictionary, out var found)
            && found is ResourceDictionary themed && themed.TryGetValue(key, out var brush) && brush is Brush value)
        {
            return value;
        }
        return (Brush)resources[key];
    }

    /// <summary>The options, separated by "|".</summary>
    public string Options
    {
        get => string.Join('|', _items);
        set { _items = value.Split('|'); Build(); }
    }

    /// <summary>Optional colours (#RRGGBB) for the options, separated by "|"; "" shows a glyph instead.</summary>
    public string Swatches
    {
        get => _swatches is null ? string.Empty : string.Join('|', _swatches);
        set { _swatches = string.IsNullOrEmpty(value) ? null : value.Split('|'); Build(); }
    }

    /// <summary>Gives every segment the same width and fills the available width.</summary>
    public bool Stretch
    {
        get => _stretch;
        set { _stretch = value; HorizontalAlignment = value ? HorizontalAlignment.Stretch : HorizontalAlignment.Left; Build(); }
    }

    public IReadOnlyList<string> Items => _items;

    public int SelectedIndex
    {
        get => _selectedIndex;
        set => Select(value < 0 || value >= _items.Length ? -1 : value);
    }

    public object? SelectedItem
    {
        get => _selectedIndex >= 0 ? _items[_selectedIndex] : null;
        set => Select(value is string text ? Array.IndexOf(_items, text) : -1);
    }

    private void Select(int index)
    {
        if (index == _selectedIndex) { return; }
        var removed = _selectedIndex >= 0 ? new object[] { _items[_selectedIndex] } : [];
        _selectedIndex = index;
        _setting = true;
        try { for (var i = 0; i < _buttons.Count; i++) { _buttons[i].IsChecked = i == index; } }
        finally { _setting = false; }
        var added = index >= 0 ? new object[] { _items[index] } : [];
        SelectionChanged?.Invoke(this, new SelectionChangedEventArgs(removed, added));
    }

    private void Build()
    {
        _segments.Children.Clear();
        _segments.ColumnDefinitions.Clear();
        _buttons.Clear();
        for (var i = 0; i < _items.Length; i++)
        {
            var index = i;
            var name = _items[i];
            _segments.ColumnDefinitions.Add(new() { Width = _stretch ? new(1, GridUnitType.Star) : GridLength.Auto });
            var button = new RadioButton
            {
                GroupName = _group, IsChecked = i == _selectedIndex,
                Style = (Style)Application.Current.Resources["SegmentStyle"],
            };
            AutomationProperties.SetName(button, name);
            if (_swatches is { } swatches && i < swatches.Length)
            {
                button.Content = Swatch(swatches[i]);
                ToolTipService.SetToolTip(button, name);
            }
            else { button.Content = name; }
            button.Checked += (_, _) => { if (!_setting) { Select(index); } };
            Grid.SetColumn(button, i);
            _segments.Children.Add(button);
            _buttons.Add(button);
        }
    }

    private static FrameworkElement Swatch(string color)
    {
        if (!UiPreferences.TryNormalizeTint(color, out var hex))
        {
            // The "custom" option: a quiet glyph where the dot would be.
            return new FontIcon { Glyph = "\uE790", FontSize = 14, Width = 18, Height = 18 };
        }
        var value = Convert.ToUInt32(hex[1..], 16);
        return new Ellipse
        {
            Width = 18, Height = 18,
            Fill = new SolidColorBrush(Windows.UI.Color.FromArgb(255, (byte)(value >> 16), (byte)(value >> 8), (byte)value)),
            Stroke = new SolidColorBrush(Windows.UI.Color.FromArgb(48, 128, 128, 128)), StrokeThickness = 1,
        };
    }

    protected override AutomationPeer OnCreateAutomationPeer() => new Peer(this);

    private sealed class Peer(SegmentedChoice owner) : FrameworkElementAutomationPeer(owner)
    {
        protected override AutomationControlType GetAutomationControlTypeCore() => AutomationControlType.Group;
        protected override string GetClassNameCore() => nameof(SegmentedChoice);
        protected override bool IsControlElementCore() => true;
    }
}
