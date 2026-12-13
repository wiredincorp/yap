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
    /// <summary>One row: a built-in effect, or a plugin with its builds.</summary>
    private sealed record Choice(string Name, string Detail, string Tag, string Glyph, Func<EffectConfig> Create, PluginGroup? Plugin)
    {
        public bool IsBuiltIn => Plugin is null;
    }

    private static readonly (EffectKind Kind, string Glyph, string Description)[] BuiltIns =
    [
        (EffectKind.Gain, "\uE995", "Make the sound louder or quieter."),
        (EffectKind.HighPass, "\uE9D9", "Reduce low rumble and desk vibrations."),
        (EffectKind.Equalizer, "\uE9E9", "Adjust bass, clarity and brightness with up to eight bands."),
        (EffectKind.Gate, "\uE71C", "Reduce background noise between words."),
        (EffectKind.Compressor, "\uE9D2", "Keep loud and quiet sounds more consistent."),
        (EffectKind.Limiter, "\uEC4A", "Keep sudden peaks under control."),
        (EffectKind.NoiseSuppression, "\uF61F", "Reduce fans and steady room noise while you speak."),
    ];

    /// <summary>The built-in effects, in the order Add effect lists them.</summary>
    public static IReadOnlyList<(EffectKind Kind, string Glyph, string Description)> BuiltInEffects => BuiltIns;

    /// <summary>Plugin glyph: a puzzle piece.</summary>
    public const string PluginIcon = PluginGlyph;

    /// <summary>Glyph for plugins: a puzzle piece.</summary>
    private const string PluginGlyph = "";
    private const int RowLimit = 400;

    private readonly TextBox _search = new() { PlaceholderText = "Search effects" };
    private readonly StackPanel _list = new() { Spacing = 0, XYFocusKeyboardNavigation = XYFocusKeyboardNavigationMode.Enabled };
    private readonly ScrollViewer _scroller = new() { VerticalScrollBarVisibility = ScrollBarVisibility.Auto, HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled, HorizontalScrollMode = ScrollMode.Disabled };
    private readonly TextBlock _empty = TextStyles.Text("", TextStyles.SecondaryBody, wrap: true);
    private readonly HyperlinkButton _scan = new() { Content = "Scan for plugins in Settings", Padding = new(8, 4, 8, 4) };
    private IReadOnlyList<Choice> _builtIns = [];
    /// <summary>Noise suppression is left out: the chain is not for a voice.</summary>
    private readonly bool _noNoise;
    private IReadOnlyList<PluginGroup> _plugins = [];
    private int _pendingFiles;

    /// <summary>An effect was chosen.</summary>
    public event EventHandler<EffectConfig>? Chosen;
    /// <summary>The user wants to scan for plugins.</summary>
    public event EventHandler? ScanRequested;

    public EffectBrowser(bool builtInsOnly = false, bool noiseSuppression = true)
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        VerticalContentAlignment = VerticalAlignment.Stretch;
        _empty.Margin = new(8, 8, 8, 8);
        _empty.Visibility = Visibility.Collapsed;
        AutomationProperties.SetName(_search, "Search effects");
        AutomationProperties.SetAutomationId(_scroller, "EffectBrowserList");
        var results = new StackPanel { Children = { _list, _empty } };
        _scroller.Content = results;
        var root = new Grid { RowSpacing = 8, ColumnSpacing = 8 };
        root.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        root.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        root.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        root.Children.Add(_search);
        var close = new Button { Content = new FontIcon { Glyph = "", FontSize = 12 }, Width = 32, Height = 32, Style = TextStyles.Get("QuietButtonStyle") };
        AutomationProperties.SetName(close, "Close effect browser");
        close.Click += (_, _) => Dismissed?.Invoke(this, EventArgs.Empty);
        root.Children.Add(close); Grid.SetColumn(close, 1);
        root.Children.Add(_scroller); Grid.SetRow(_scroller, 1); Grid.SetColumnSpan(_scroller, 2);
        FrameworkElement footer = _scan;
        Content = root;
        // Reset renders at once; the TextChanged that follows it has nothing new to show.
        _search.TextChanged += (_, _) => { if (_search.Text != _renderedQuery) { Render(); } };
        _search.KeyDown += OnSearchKey;
        _scan.Click += (_, _) => ScanRequested?.Invoke(this, EventArgs.Empty);
        _noNoise = builtInsOnly && !noiseSuppression;
        SetCapabilities(null);
        // Favorites, hiding and recent use change from the library too.
        if (builtInsOnly)
        {
            _scan.Visibility = Visibility.Collapsed;
            _search.PlaceholderText = "Search effects";
            // Said plainly rather than leaving the user to wonder where their plugins went.
            var note = TextStyles.Text(noiseSuppression
                ? "Plugins work on your mic chain only. A channel uses yap's built-in effects."
                : "Plugins and noise suppression work on a voice: your mic chain (and noise suppression on the second input). Here, yap's other built-in effects.",
                TextStyles.SecondaryCaption, wrap: true);
            note.Margin = new(8, 0, 8, 4);
            AutomationProperties.SetAutomationId(note, "HeadphonePluginNote");
            footer = note;
        }
        else { PluginShelf.Changed += (_, _) => QueueRender(); }
        root.Children.Add(footer);
        Grid.SetRow(footer, 2);
        Grid.SetColumnSpan(footer, 2);
        // On a short page, let the note or plugin scan link scroll with the
        // results. A fixed footer can leave less than one row for the list.
        var scrollFooter = false;
        root.SizeChanged += (_, e) =>
        {
            var small = e.NewSize.Height < 255;
            if (small == scrollFooter) { return; }
            scrollFooter = small;
            if (small) { root.Children.Remove(footer); results.Children.Add(footer); }
            else { results.Children.Remove(footer); root.Children.Add(footer); }
        };
        SetPlugins([]);
    }

    public event EventHandler? Dismissed;

    /// <summary>What the connected engine can run; built-ins it can't are left out.</summary>
    public void SetCapabilities(IReadOnlyCollection<string>? capabilities)
    {
        _builtIns = BuiltIns.Where(b => NoiseGuide.Offered(b.Kind, _noNoise, capabilities))
            .Select(b => new Choice(Label(b.Kind), b.Description, "Built-in", b.Glyph, () => Default(b.Kind), null)).ToList();
        QueueRender();
    }

    public void SetPlugins(IReadOnlyList<PluginCatalogEntry> plugins)
    {
        _plugins = PluginLibrary.Group(plugins).Where(g => !g.Surround).ToList();
        UpdateScanLink();
        QueueRender();
    }

    private bool _renderQueued;
    private string? _renderedQuery;

    /// <summary>One redraw for changes made together, such as a scan's new list and its "new" marks.</summary>
    private void QueueRender()
    {
        if (_renderQueued) { return; }
        _renderQueued = true;
        DispatcherQueue.TryEnqueue(() => { _renderQueued = false; Render(); });
    }

    /// <summary>Plugin files that changed since the last scan; the footer offers to scan them.</summary>
    public void SetPendingScan(int files)
    {
        _pendingFiles = files;
        UpdateScanLink();
    }

    private void UpdateScanLink() => _scan.Content =
        _pendingFiles > 0 ? (_pendingFiles == 1 ? "1 new or updated plugin file · Scan now" : $"{_pendingFiles} new or updated plugin files · Scan now")
        : _plugins.Count == 0 ? "Find plugins in Settings"
        : "Rescan plugins in Settings";

    /// <summary>Clears the search, ready for typing.</summary>
    public void Reset()
    {
        if (_search.Text.Length == 0 && _renderedQuery == string.Empty) { return; }
        _search.Text = string.Empty;
        Render();
    }

    /// <summary>
    /// As the browser opens, its first rows come in one after another from the
    /// top; the rest are below the fold and are simply there.
    /// </summary>
    public void PlayEntrance() =>
        Motion.Stagger(_list.Children.Take(Motion.StaggerLimit * 2));

    public void FocusSearch()
    {
        _scroller.ChangeView(null, 0, null, disableAnimation: true);
        _search.Focus(FocusState.Programmatic);
    }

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

    private void Choose(Choice? choice, PluginVariant? variant = null)
    {
        if (choice is null) { return; }
        if (choice.Plugin is { } plugin)
        {
            var entry = (variant ?? plugin.Preferred).Entry;
            PluginShelf.Update(state => state.WithUsed(plugin.Key));
            Chosen?.Invoke(this, new EffectConfig { Kind = EffectKind.Plugin, Plugin = entry.ToPluginRef() });
            return;
        }
        Chosen?.Invoke(this, choice.Create());
    }

    private Choice PluginChoice(PluginGroup group)
    {
        var detail = string.IsNullOrWhiteSpace(group.Vendor) ? PluginLibrary.Format(group.Preferred.Entry.ClassId) : group.Vendor;
        if (group.Variants.Count > 1) { detail += $" · {group.Preferred.Label}, also {string.Join(", ", group.Variants.Skip(1).Select(v => v.Label))}"; }
        return new Choice(group.Name, detail, PluginLibrary.Category(group.SubCategories), PluginGlyph,
            () => new EffectConfig { Kind = EffectKind.Plugin, Plugin = group.Preferred.Entry.ToPluginRef() }, group);
    }

    internal static string SearchTerms(string name) => name switch
    {
        "Gain" => "volume boost too quiet level",
        "High-pass" => "low cut thump hum",
        "Parametric EQ" => "tone treble harsh muffled de-ess dynamic spectrum",
        "Gate" => "keyboard silence speech cutoff voice",
        "Compressor" => "uneven dynamics levelling",
        "Limiter" => "clipping distortion loud peaks",
        "Noise suppression" => "fan hiss noise reduction denoise hum",
        _ => "",
    };

    private void Render()
    {
        _renderedQuery = _search.Text;
        var shelf = PluginShelf.State;
        var words = PluginLibrary.Words(_search.Text);
        var plugins = _plugins.Where(g => !shelf.IsHidden(g.Key)).ToList();
        var sections = new List<(string Title, IReadOnlyList<Choice> Choices)>();
        var builtIns = _builtIns.Where(c => words.All(w => $"{c.Name} {c.Detail} {SearchTerms(c.Name)} built-in".Contains(w, StringComparison.CurrentCultureIgnoreCase))).ToList();
        if (words.Length == 0)
        {
            var byKey = plugins.ToDictionary(g => g.Key);
            var favorites = plugins.Where(g => shelf.IsFavorite(g.Key)).Select(PluginChoice).ToList();
            // What you reach for again goes first, favorites or not; most recent at the top.
            var recent = shelf.Recent.Where(byKey.ContainsKey).Select(k => PluginChoice(byKey[k])).ToList();
            if (recent.Count > 0) { sections.Add(("Recently used", recent)); }
            if (favorites.Count > 0) { sections.Add(("Favorites", favorites)); }
            sections.Add(("Built-in effects", builtIns));
            if (plugins.Count > 0) { sections.Add(("All plugins", plugins.Select(PluginChoice).ToList())); }
        }
        else
        {
            if (builtIns.Count > 0) { sections.Add(("Built-in effects", builtIns)); }
            // Favorites first among the matches.
            var matches = plugins.Where(g => PluginLibrary.Matches(g, words))
                .OrderByDescending(g => shelf.IsFavorite(g.Key)).Select(PluginChoice).ToList();
            if (matches.Count > 0) { sections.Add(("Plugins", matches)); }
        }
        _list.Children.Clear();
        foreach (var (title, choices) in sections)
        {
            _list.Children.Add(Header(choices.Count > RowLimit ? $"{title} · first {RowLimit} of {choices.Count}, search to narrow" : $"{title} · {choices.Count}"));
            foreach (var choice in choices.Take(RowLimit)) { _list.Children.Add(Row(choice, shelf)); }
        }
        var any = sections.Any(s => s.Choices.Count > 0);
        _empty.Text = _search.Text.Contains("echo", StringComparison.OrdinalIgnoreCase)
            ? "For echo, try headphones and turn off mic monitoring. These effects don’t cancel echoes."
            : $"Nothing matches “{_search.Text}”. Try “bass”, “volume” or “keyboard”." + (shelf.Hidden.Count > 0 ? " Hidden plugins are listed under Settings › Plugins." : string.Empty);
        _empty.Visibility = any ? Visibility.Collapsed : Visibility.Visible;
    }

    private static TextBlock Header(string text)
    {
        var header = TextStyles.Text(text, TextStyles.BodyStrong);
        header.Margin = new(8, 12, 8, 4);
        return header;
    }

    private Button Row(Choice choice, PluginShelfState shelf)
    {
        var grid = new Grid { ColumnSpacing = 12, Padding = new(0, 8, 0, 8) };
        grid.ColumnDefinitions.Add(new() { Width = new(32) });
        grid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        grid.Children.Add(Badge(choice.Glyph, 32));
        var text = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
        var title = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6 };
        title.Children.Add(TextStyles.Text(choice.Name, TextStyles.BodyStrong));
        var favorite = choice.Plugin is { } p && shelf.IsFavorite(p.Key);
        if (favorite)
        {
            title.Children.Add(new FontIcon { Glyph = "", FontSize = 11, VerticalAlignment = VerticalAlignment.Center, Foreground = (Brush)Application.Current.Resources["AccentTextFillColorPrimaryBrush"] });
        }
        text.Children.Add(title);
        text.Children.Add(TextStyles.Text(choice.Detail, TextStyles.SecondaryCaption));
        grid.Children.Add(text); Grid.SetColumn(text, 1);
        // The section header already says "Built-in"; plugins show their category, and "New" after a scan.
        if (!choice.IsBuiltIn)
        {
            var isNew = shelf.IsNew(choice.Plugin!.Key);
            var tag = TextStyles.Text(isNew ? $"New · {choice.Tag}" : choice.Tag, TextStyles.SecondaryCaption);
            tag.VerticalAlignment = VerticalAlignment.Center;
            grid.Children.Add(tag); Grid.SetColumn(tag, 2);
        }
        var item = new Button
        {
            Content = grid, Tag = choice, HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch,
            Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent), BorderThickness = new(0), Padding = new(8, 0, 8, 0), CornerRadius = new(8),
        };
        AutomationProperties.SetName(item, choice.IsBuiltIn ? $"Add {choice.Name}" : $"Add plugin {choice.Name}");
        item.Click += (_, _) => Choose(choice);
        if (choice.Plugin is { } plugin)
        {
            // Filled as it opens, so a long list costs nothing until a menu is used.
            var menu = new MenuFlyout();
            menu.Opening += (_, _) => { menu.Items.Clear(); FillPluginMenu(menu, choice, plugin); };
            item.ContextFlyout = menu;
            ToolTipService.SetToolTip(item, "Right-click for other builds, favorites and hiding");
        }
        return item;
    }

    /// <summary>Right-click on a plugin: add another build, favorite it, or hide it.</summary>
    private void FillPluginMenu(MenuFlyout menu, Choice choice, PluginGroup plugin)
    {
        var favorite = PluginShelf.State.IsFavorite(plugin.Key);
        if (plugin.Variants.Count > 1)
        {
            foreach (var variant in plugin.Variants)
            {
                var add = new MenuFlyoutItem { Text = $"Add {variant.Label}" + (variant == plugin.Preferred ? " (default)" : string.Empty) };
                var chosen = variant;
                add.Click += (_, _) => Choose(choice, chosen);
                menu.Items.Add(add);
            }
            menu.Items.Add(new MenuFlyoutSeparator());
        }
        var star = new MenuFlyoutItem { Text = favorite ? "Remove from favorites" : "Add to favorites", Icon = new FontIcon { Glyph = favorite ? "" : "" } };
        star.Click += (_, _) => PluginShelf.Update(state => state.WithFavorite(plugin.Key, !favorite));
        menu.Items.Add(star);
        var hide = new MenuFlyoutItem { Text = "Hide from this list", Icon = new FontIcon { Glyph = "" } };
        hide.Click += (_, _) => PluginShelf.Update(state => state.WithHidden(plugin.Key, true));
        menu.Items.Add(hide);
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

    public static string Label(EffectKind kind) => kind switch
    {
        EffectKind.HighPass => "High-pass", EffectKind.Equalizer => "Parametric EQ", EffectKind.Plugin => "Plugin",
        EffectKind.NoiseSuppression => "Noise suppression", _ => kind.ToString()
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
