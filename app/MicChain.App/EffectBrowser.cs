using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;

namespace MicChain.App;

/// <summary>
/// The Add effect panel: one search box over yap's built-in effects and every
/// scanned plugin, grouped, filterable and usable from the keyboard.
/// </summary>
public sealed class EffectBrowser : UserControl
{
    private sealed record Choice(string Name, string Detail, string Tag, string Glyph, Func<EffectConfig> Create, string Search);

    private static readonly (EffectKind Kind, string Glyph, string Description)[] BuiltIns =
    [
        (EffectKind.Gain, "", "Level boost or cut"),
        (EffectKind.HighPass, "", "Remove rumble and low hum"),
        (EffectKind.Equalizer, "", "Shape tone with up to 8 bands: bells, shelves, cuts and notch"),
        (EffectKind.Gate, "", "Silence background noise between words"),
        (EffectKind.Compressor, "", "Even out loud and quiet speech"),
        (EffectKind.Limiter, "", "Stop peaks from clipping"),
    ];

    /// <summary>Glyph for plugins: a puzzle piece.</summary>
    private const string PluginGlyph = "";

    private readonly TextBox _search = new() { PlaceholderText = "Search effects and plugins" };
    private readonly StackPanel _list = new() { Spacing = 0, XYFocusKeyboardNavigation = XYFocusKeyboardNavigationMode.Enabled };
    private readonly ScrollViewer _scroller = new() { VerticalScrollBarVisibility = ScrollBarVisibility.Auto, HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled, HorizontalScrollMode = ScrollMode.Disabled };
    private readonly TextBlock _empty = TextStyles.Text("", TextStyles.SecondaryBody, wrap: true);
    private readonly HyperlinkButton _scan = new() { Content = "Scan for plugins in Settings", Padding = new(8, 4, 8, 4) };
    private IReadOnlyList<Choice> _choices = [];

    /// <summary>An effect was chosen.</summary>
    public event EventHandler<EffectConfig>? Chosen;
    /// <summary>The user wants to scan for plugins.</summary>
    public event EventHandler? ScanRequested;

    public EffectBrowser()
    {
        Width = 400;
        // Grow with the list up to the room available, so plugins are not hidden below a fixed height.
        MaxHeight = 480;
        _empty.Margin = new(8, 8, 8, 8);
        _empty.Visibility = Visibility.Collapsed;
        AutomationProperties.SetName(_search, "Search effects");
        AutomationProperties.SetAutomationId(_scroller, "EffectBrowserList");
        _scroller.Content = _list;
        var root = new Grid { RowSpacing = 8 };
        root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        root.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        root.Children.Add(_search);
        root.Children.Add(_scroller); Grid.SetRow(_scroller, 1);
        root.Children.Add(_empty); Grid.SetRow(_empty, 2);
        root.Children.Add(_scan); Grid.SetRow(_scan, 3);
        Content = root;
        _search.TextChanged += (_, _) => Render();
        _search.KeyDown += OnSearchKey;
        _scan.Click += (_, _) => ScanRequested?.Invoke(this, EventArgs.Empty);
        SetPlugins([]);
    }

    /// <summary>Largest height the browser takes, kept inside the flyout presenter's own 758 px cap.</summary>
    public const double MaxBrowserHeight = 720;

    /// <summary>Constrain the whole browser so only its result list scrolls.</summary>
    public void FitViewport(double width, double height)
    {
        Width = Math.Clamp(width - 48, 160, 400);
        MaxHeight = Math.Clamp(height - 32, 80, MaxBrowserHeight);
    }

    public void SetPlugins(IReadOnlyList<PluginCatalogEntry> plugins)
    {
        var choices = BuiltIns.Select(b => new Choice(Label(b.Kind), b.Description, "Built-in", b.Glyph, () => Default(b.Kind), $"{Label(b.Kind)} {b.Description} built-in")).ToList();
        choices.AddRange(plugins
            .DistinctBy(p => (p.Path, p.ClassId))
            .OrderBy(p => p.Name, StringComparer.CurrentCultureIgnoreCase)
            .Select(p => new Choice(p.Name, string.IsNullOrWhiteSpace(p.Vendor) ? "VST3" : p.Vendor, Category(p.SubCategories), PluginGlyph,
                () => new EffectConfig { Kind = EffectKind.Plugin, Plugin = p.ToPluginRef() }, $"{p.Name} {p.Vendor} {p.SubCategories} vst3 plugin")));
        _choices = choices;
        _scan.Content = plugins.Count == 0 ? "No plugins yet · scan in Settings" : "Rescan plugins in Settings";
        Render();
    }

    /// <summary>Clears the search and focuses it, ready for typing.</summary>
    public void Reset()
    {
        _search.Text = string.Empty;
        Render();
    }

    public void FocusSearch() => _search.Focus(FocusState.Programmatic);

    private void OnSearchKey(object sender, KeyRoutedEventArgs e)
    {
        if (e.Key == Windows.System.VirtualKey.Down)
        {
            _list.Children.OfType<Button>().FirstOrDefault()?.Focus(FocusState.Keyboard);
            e.Handled = true;
        }
        else if (e.Key == Windows.System.VirtualKey.Enter)
        {
            Choose(_list.Children.OfType<Button>().Select(b => b.Tag).OfType<Choice>().FirstOrDefault());
            e.Handled = true;
        }
    }

    private void Choose(Choice? choice)
    {
        if (choice is null) { return; }
        Chosen?.Invoke(this, choice.Create());
    }

    private void Render()
    {
        var words = _search.Text.Split(' ', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
        var matches = _choices.Where(c => words.All(w => c.Search.Contains(w, StringComparison.CurrentCultureIgnoreCase))).ToList();
        _list.Children.Clear();
        foreach (var group in matches.GroupBy(c => c.Tag == "Built-in" ? "Built-in effects" : "Plugins"))
        {
            _list.Children.Add(Header($"{group.Key} · {group.Count()}"));
            foreach (var choice in group.Take(300)) { _list.Children.Add(Row(choice)); }
        }
        _empty.Text = $"Nothing matches “{_search.Text}”.";
        _empty.Visibility = matches.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    private static TextBlock Header(string text)
    {
        var header = TextStyles.Text(text, TextStyles.BodyStrong);
        header.Margin = new(8, 12, 8, 4);
        return header;
    }

    /// <summary>
    /// An effect's icon in a square of the given size, used in the browser and
    /// the editor heading: a solid glyph in the accent colour, with no tile behind it.
    /// </summary>
    public static Border Badge(EffectConfig value, double size) => Badge(Glyph(value), size);

    /// <summary>An effect's solid glyph at the given font size, for list rows.</summary>
    public static FontIcon Icon(EffectConfig value, double fontSize) => new()
    {
        Glyph = Glyph(value), FontSize = fontSize, VerticalAlignment = VerticalAlignment.Center, HorizontalAlignment = HorizontalAlignment.Center,
        Style = TextStyles.Get("EffectIconStyle"),
    };

    private static Border Badge(string glyph, double size) => new()
    {
        Width = size, Height = size, VerticalAlignment = VerticalAlignment.Center,
        Child = new FontIcon { Glyph = glyph, FontSize = size >= 40 ? 22 : 18, Style = TextStyles.Get("EffectIconStyle") },
    };

    private Button Row(Choice choice)
    {
        var grid = new Grid { ColumnSpacing = 12, Padding = new(0, 8, 0, 8) };
        grid.ColumnDefinitions.Add(new() { Width = new(32) });
        grid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        grid.Children.Add(Badge(choice.Glyph, 32));
        var text = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
        text.Children.Add(TextStyles.Text(choice.Name, TextStyles.BodyStrong));
        text.Children.Add(TextStyles.Text(choice.Detail, TextStyles.SecondaryCaption));
        grid.Children.Add(text); Grid.SetColumn(text, 1);
        // The group header already says "Built-in"; plugins show their category.
        if (choice.Tag != "Built-in")
        {
            var tag = TextStyles.Text(choice.Tag, TextStyles.SecondaryCaption);
            tag.VerticalAlignment = VerticalAlignment.Center;
            grid.Children.Add(tag); Grid.SetColumn(tag, 2);
        }
        var item = new Button
        {
            Content = grid, Tag = choice, HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch,
            Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent), BorderThickness = new(0), Padding = new(8, 0, 8, 0), CornerRadius = new(8),
        };
        AutomationProperties.SetName(item, choice.Tag == "Built-in" ? $"Add {choice.Name}" : $"Add plugin {choice.Name}");
        item.Click += (_, _) => Choose(choice);
        return item;
    }

    private static string Category(string subCategories)
    {
        var parts = subCategories.Split('|', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries)
            .Where(p => !p.Equals("Fx", StringComparison.OrdinalIgnoreCase)).ToList();
        return parts.Count == 0 ? "Effect" : string.Join(" · ", parts.Take(2));
    }

    public static string Label(EffectKind kind) => kind switch
    {
        EffectKind.HighPass => "High-pass", EffectKind.Equalizer => "Parametric EQ", EffectKind.Plugin => "Plugin", _ => kind.ToString()
    };

    public static string Glyph(EffectConfig value) =>
        value.Kind == EffectKind.Plugin ? PluginGlyph : BuiltIns.First(b => b.Kind == value.Kind).Glyph;

    public static EffectConfig Default(EffectKind kind)
    {
        var value = new EffectConfig { Kind = kind };
        if (kind == EffectKind.Equalizer) { value = value with { FrequencyHz = 1000, Bands = [] }; }
        if (kind == EffectKind.Compressor) { value = value with { ThresholdDb = -18 }; }
        return value;
    }
}
