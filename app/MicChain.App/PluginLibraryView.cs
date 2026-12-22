using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;

namespace MicChain.App;

/// <summary>
/// The scanned plugin library: one row per plugin with its Mono/Stereo builds
/// as variants, favorites, hiding, a filter for each, and the files a scan
/// could not open with the reason and what to do. The folders yap scans are in
/// a pane on the left (a dropdown when narrow), below the library shortcuts.
/// </summary>
public sealed class PluginLibraryView : UserControl
{
    private const int RowLimit = 400;
    private static readonly string[] Filters = ["All", "Favorites", "New", "Hidden", "Surround"];

    private readonly TextBox _search = new() { PlaceholderText = "Search plugins, vendors or types" };
    private readonly CompactFilterBar _filter = new(Filters);
    private readonly ListView _list = new() { SelectionMode = ListViewSelectionMode.None, IsItemClickEnabled = false };
    private readonly TextBlock _summary = TextStyles.Text("", TextStyles.SecondaryBody, wrap: true);
    private readonly TextBlock _empty = TextStyles.Text("", TextStyles.SecondaryBody, wrap: true);
    private readonly InfoBar _pending = new() { Severity = InfoBarSeverity.Informational, IsClosable = false, IsOpen = false };
    private readonly StackPanel _problems = new() { Spacing = 8 };
    private readonly Expander _problemsExpander = new() { HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch, Visibility = Visibility.Collapsed };
    private readonly StackPanel _leftovers = new() { Spacing = 6 };
    private readonly Expander _leftoversExpander = new() { HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch, Visibility = Visibility.Collapsed };
    // Same left and right padding as a row, so the headings sit over their columns.
    private readonly Grid _header = new() { ColumnSpacing = 12, Padding = new(12, 12, 16, 8) };
    private readonly Border _table = TextStyles.Card();
    private readonly PluginFilterBar _filters = new(builtIns: false, plugins: true, shortcuts: false);
    private readonly PluginFolderList _folderPane = new() { VerticalAlignment = VerticalAlignment.Top };
    private readonly Button _addFolder = new();
    private readonly TextBlock _folderNote = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private string? _folder;
    private bool _twoPanes = true;
    private (IReadOnlyList<PluginFolder>, IReadOnlyList<PluginGroup>, PluginShelfState, int)? _foldersShown;
    /// <summary>The folder pane shows from this width.</summary>
    private const double TwoPaneWidth = 800;
    private double _sidebarWidth = 272;
    private IReadOnlyList<PluginGroup> _groups = [];
    private IReadOnlyDictionary<string, MicChain.EngineClient.PluginCompatibility> _compatibility =
        new Dictionary<string, MicChain.EngineClient.PluginCompatibility>();
    private bool _wide;
    private readonly DispatcherTimer _searchDelay = new() { Interval = TimeSpan.FromMilliseconds(150) };
    private bool _renderQueued;

    public event EventHandler<PluginCatalogEntry>? AddRequested;
    /// <summary>The user asked to scan, from the "files changed" notice.</summary>
    public event EventHandler? ScanRequested;

    public PluginLibraryView()
    {
        AutomationProperties.SetName(_search, "Search plugins");
        AutomationProperties.SetName(_filter, "Show plugins");
        AutomationProperties.SetAutomationId(_filter, "PluginLibraryFilter");
        AutomationProperties.SetAutomationId(_list, "PluginLibrary");
        // No built-in item transitions: the rows come in with a stagger when the
        // list is shown, searched or filtered (Render), and a favorite or hide
        // redraws in place without the whole list animating again.
        _list.ItemContainerTransitions = new Microsoft.UI.Xaml.Media.Animation.TransitionCollection();
        _filter.SelectedIndex = 0;
        var root = new StackPanel { Spacing = 12 };

        var scan = new Button { Content = "Scan now" };
        scan.Click += (_, _) => ScanRequested?.Invoke(this, EventArgs.Empty);
        _pending.ActionButton = scan;
        root.Children.Add(_pending);

        var table = new StackPanel();
        table.Children.Add(_header);
        table.Children.Add(_list);
        _table.Padding = new(0, 0, 0, 4);
        _table.Child = table;
        // Keep shortcuts above folders and line the search up with the results.
        var split = new Grid { ColumnSpacing = 12, RowSpacing = 8 };
        var sidebar = new ColumnDefinition { Width = new(_sidebarWidth) };
        split.ColumnDefinitions.Add(sidebar);
        split.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        for (var row = 0; row < 3; row++) { split.RowDefinitions.Add(new() { Height = GridLength.Auto }); }
        var shortcuts = new ScrollViewer
        {
            Content = _filter, HorizontalScrollBarVisibility = ScrollBarVisibility.Auto,
            VerticalScrollBarVisibility = ScrollBarVisibility.Disabled, VerticalAlignment = VerticalAlignment.Center,
        };
        split.Children.Add(shortcuts);
        _filter.SizeChanged += (_, e) =>
        {
            _sidebarWidth = Math.Clamp(Math.Ceiling(e.NewSize.Width), 256, 320);
            if (_twoPanes) { sidebar.Width = new(_sidebarWidth); }
        };
        split.Children.Add(_search); Grid.SetColumn(_search, 1);
        _search.VerticalAlignment = VerticalAlignment.Center;
        var folderCard = TextStyles.Card(_folderPane);
        folderCard.Padding = new(4, 8, 4, 8);
        folderCard.VerticalAlignment = VerticalAlignment.Top;
        var left = new StackPanel { Spacing = 8, Children = { folderCard } };
        split.Children.Add(left); Grid.SetRow(left, 1);
        var right = new StackPanel { Spacing = 8, Children = { _filters, _summary } };
        right.Children.Add(_table);
        _empty.Visibility = Visibility.Collapsed;
        right.Children.Add(_empty);
        split.Children.Add(right); Grid.SetRow(right, 1); Grid.SetColumn(right, 1);
        root.Children.Add(split);

        // Keep Add folder in reach even when there are hundreds of results.
        _addFolder.Content = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, Children = { new FontIcon { Glyph = "\uE8F4", FontSize = 14 }, new TextBlock { Text = "Add folder" } } };
        _addFolder.VerticalAlignment = VerticalAlignment.Center;
        AutomationProperties.SetName(_addFolder, "Add a plugin folder");
        AutomationProperties.SetAutomationId(_addFolder, "LibraryAddPluginFolder");
        ToolTipService.SetToolTip(_addFolder, "Choose a folder of VST3 or VST2 plugins. yap scans it safely, each file in its own process.");
        _addFolder.Click += async (_, _) => await AddFolderAsync();
        _folderNote.Text = "Standard VST folders are always scanned. Right-click a folder to rescan or remove it.";
        _folderNote.VerticalAlignment = VerticalAlignment.Center;
        left.Children.Add(_addFolder);
        left.Children.Add(_folderNote);

        _problemsExpander.Content = _problems;
        root.Children.Add(_problemsExpander);
        _leftoversExpander.Content = _leftovers;
        root.Children.Add(_leftoversExpander);
        Content = root;

        // A pause in typing redraws once, rather than a few hundred rows per key.
        _searchDelay.Tick += (_, _) => { _searchDelay.Stop(); Render(animate: true); };
        _search.TextChanged += (_, _) => { _searchDelay.Stop(); _searchDelay.Start(); };
        _filter.SelectionChanged += (_, _) => { UpdateFolders(); Render(animate: true); };
        _filters.Changed += (_, _) =>
        {
            // The dropdown and the pane show the same folder; "Clear filters" resets both.
            _folder = _filters.Folder; _folderPane.Selected = _folder;
            Render(animate: true);
        };
        _folderPane.SelectionChanged += (_, _) => { _folder = _folderPane.Selected; _filters.Folder = _folder; Render(animate: true); };
        PluginShelf.Changed += (_, _) => { UpdateFolders(); QueueRender(); };
        PluginFolderHost.Changed += (_, _) => { if (DispatcherQueue.HasThreadAccess) { UpdateFolders(); } else { DispatcherQueue.TryEnqueue(UpdateFolders); } };
        right.SizeChanged += (_, e) =>
        {
            var wide = e.NewSize.Width >= 600;
            if (wide != _wide) { _wide = wide; Render(); }
        };
        SizeChanged += (_, e) =>
        {
            var two = e.NewSize.Width >= TwoPaneWidth;
            if (two == _twoPanes) { return; }
            _twoPanes = two;
            sidebar.Width = two ? new(_sidebarWidth) : new(1, GridUnitType.Star);
            split.ColumnDefinitions[1].Width = two ? new(1, GridUnitType.Star) : GridLength.Auto;
            folderCard.Visibility = _folderNote.Visibility = two ? Visibility.Visible : Visibility.Collapsed;
            left.VerticalAlignment = two ? VerticalAlignment.Top : VerticalAlignment.Center;
            _filters.ShowFolder = !two;
            Grid.SetColumn(left, two ? 0 : 1);
            Grid.SetColumn(_search, two ? 1 : 0);
            Grid.SetRow(_search, two ? 0 : 1);
            Grid.SetColumnSpan(shortcuts, two ? 1 : 2);
            Grid.SetColumn(right, two ? 1 : 0);
            Grid.SetRow(right, two ? 1 : 2);
            Grid.SetColumnSpan(right, two ? 1 : 2);
        };
        UpdateFolders();
        Render();
    }

    public void SetEntries(IReadOnlyList<PluginCatalogEntry> entries) { _groups = PluginLibrary.Group(entries); UpdateFolders(); QueueRender(); }

    /// <summary>The folders with their plugin counts, and the vendors and categories to filter by.</summary>
    private void UpdateFolders()
    {
        var scanning = PluginFolderHost.Scanning;
        _addFolder.IsEnabled = !scanning && PluginFolderHost.AddFolder is not null;
        var folders = PluginFolderHost.Folders;
        var key = (folders, _groups, PluginShelf.State, _filter.SelectedIndex);
        if (key == _foldersShown) { return; }
        _foldersShown = key;
        var shown = Shortcut(PluginShelf.State).ToList();
        _folderPane.Update(folders, PluginFilter.FolderCounts(shown, folders), shown.Count, null);
        _filters.SetOptions(PluginFilter.Vendors(_groups, builtIns: false), PluginFilter.AllCategories(_groups, []),
            folders.Where(f => f.Exists || !f.Standard).Select(f => ((string?)f.Path, f.Label)).ToList());
    }

    private async Task AddFolderAsync()
    {
        if (PluginFolderHost.AddFolder is not { } add) { return; }
        var folder = await add();
        if (folder is null) { return; }
        _folder = folder;
        _folderPane.Selected = folder;
        _filters.Folder = folder;
        Render(animate: true);
    }

    /// <summary>One redraw for any number of changes made together, such as a scan's new list and its "new" marks.</summary>
    private void QueueRender()
    {
        if (_renderQueued) { return; }
        _renderQueued = true;
        DispatcherQueue.TryEnqueue(() => { _renderQueued = false; Render(); });
    }

    /// <summary>What each plugin did the first time yap loaded it, shown under its name.</summary>
    public void SetCompatibility(IReadOnlyList<MicChain.EngineClient.PluginCompatibility> records)
    {
        _compatibility = PluginCatalog.CompatibilityIndex(records);
        QueueRender();
    }

    /// <summary>Plugin files that are new or changed since the last scan, found at startup without opening them.</summary>
    public void SetPendingFiles(int count)
    {
        _pending.IsOpen = count > 0;
        _pending.Title = count == 1 ? "1 plugin file is new or updated" : $"{count} plugin files are new or updated";
        _pending.Message = "Scan to add them. Only these files are opened; the rest keep what the last scan found.";
    }

    /// <param name="problems">Files that could not be opened, each "file: reason".</param>
    /// <param name="leftovers">Plugin folders with no plugin inside, as uninstallers leave them.</param>
    public void SetProblems(IReadOnlyList<string> problems, IReadOnlyList<string> leftovers)
    {
        _problems.Children.Clear();
        if (problems.Count > 0)
        {
            _problems.Children.Add(TextStyles.Text("Each file opens in its own process, so these did not affect yap. Scan again after updating or reinstalling a plugin.", TextStyles.SecondaryCaption, wrap: true));
        }
        foreach (var problem in problems)
        {
            var line = TextStyles.Text(problem, TextStyles.Body, wrap: true);
            line.IsTextSelectionEnabled = true;
            _problems.Children.Add(line);
        }
        _problemsExpander.Header = problems.Count == 1 ? "1 plugin file could not be opened" : $"{problems.Count} plugin files could not be opened";
        _problemsExpander.Visibility = problems.Count == 0 ? Visibility.Collapsed : Visibility.Visible;

        _leftovers.Children.Clear();
        _leftovers.Children.Add(TextStyles.Text("These folders hold no plugin, usually because the plugin was uninstalled. yap skips them; you can delete them.", TextStyles.SecondaryCaption, wrap: true));
        foreach (var folder in leftovers)
        {
            var row = new Grid { ColumnSpacing = 8 };
            row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            var path = TextStyles.Text(folder, TextStyles.Body);
            path.VerticalAlignment = VerticalAlignment.Center;
            ToolTipService.SetToolTip(path, folder);
            row.Children.Add(path);
            var show = new HyperlinkButton { Content = "Show in File Explorer", Padding = new(6, 2, 6, 2) };
            AutomationProperties.SetName(show, $"Show {Path.GetFileName(folder)} in File Explorer");
            show.Click += (_, _) => ShowInExplorer(folder);
            row.Children.Add(show); Grid.SetColumn(show, 1);
            _leftovers.Children.Add(row);
        }
        _leftoversExpander.Header = leftovers.Count == 1 ? "1 leftover plugin folder" : $"{leftovers.Count} leftover plugin folders";
        _leftoversExpander.Visibility = leftovers.Count == 0 ? Visibility.Collapsed : Visibility.Visible;
    }

    private IEnumerable<PluginGroup> Filtered(PluginShelfState shelf)
    {
        var filter = _filters.Filter with { Folder = _folder };
        return Shortcut(shelf).Where(g => PluginFilter.Matches(g, filter, shelf));
    }

    private IEnumerable<PluginGroup> Shortcut(PluginShelfState shelf) => Filters[Math.Max(0, _filter.SelectedIndex)] switch
    {
        "Favorites" => _groups.Where(g => shelf.IsFavorite(g.Key)),
        "New" => _groups.Where(g => shelf.IsNew(g.Key)),
        "Hidden" => _groups.Where(g => shelf.IsHidden(g.Key)),
        "Surround" => _groups.Where(g => g.Surround),
        _ => _groups.Where(g => !g.Surround && !shelf.IsHidden(g.Key)),
    };

    private void Columns(Grid grid)
    {
        grid.ColumnDefinitions.Clear();
        grid.ColumnDefinitions.Add(new() { Width = new(32) });
        grid.ColumnDefinitions.Add(new() { Width = new(2.2, GridUnitType.Star) });
        if (_wide)
        {
            grid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            grid.ColumnDefinitions.Add(new() { Width = new(1.2, GridUnitType.Star) });
        }
        // A fixed width for Add and ⋯, whether Add has a drop-down or not, so every
        // row's columns line up with the headings.
        grid.ColumnDefinitions.Add(new() { Width = new(ActionsWidth) });
    }

    private const double ActionsWidth = 124;

    /// <summary>The rows come in again, one after another from the top, as the library is shown.</summary>
    public void PlayEntrance() => Motion.Stagger(_list.Items.OfType<UIElement>().Take(Motion.StaggerLimit * 2));

    private void Render(bool animate = false)
    {
        var shelf = PluginShelf.State;
        var words = PluginLibrary.Words(_search.Text);
        var shown = Filtered(shelf).ToList();
        var matches = shown.Where(g => PluginLibrary.Matches(g, words)).ToList();
        var filter = Filters[Math.Max(0, _filter.SelectedIndex)];
        _summary.Text = _groups.Count == 0
            ? "No plugins scanned yet. Scan to find installed VST3 and VST2 effects."
            : (words.Length == 0 ? $"{shown.Count} {FilterNoun(filter, shown.Count)}" : $"{matches.Count} of {shown.Count} {FilterNoun(filter, shown.Count)}")
              + (filter == "All" ? Extras(shelf) : string.Empty)
              + (matches.Count > RowLimit ? $" · showing the first {RowLimit}, search to narrow" : string.Empty);
        _empty.Text = _groups.Count == 0 ? string.Empty : !(_filters.Filter with { Folder = _folder }).IsDefault && shown.Count == 0
            ? (_folder is { } folder ? $"No plugins found in {PluginFolders.Label(folder)} with these filters." : "No plugins match these filters.")
            : filter switch
        {
            "Favorites" when shown.Count == 0 => "No favorites yet. Select the star beside a plugin to keep it at the top of Add effect.",
            "New" when shown.Count == 0 => "Nothing new since the last scan.",
            "Hidden" when shown.Count == 0 => "No hidden plugins. Hide plugins you never use to keep Add effect short.",
            _ => words.Length > 0 ? $"No plugin matches “{_search.Text}”." : string.Empty,
        };
        _empty.Visibility = matches.Count == 0 && _empty.Text.Length > 0 ? Visibility.Visible : Visibility.Collapsed;

        _header.Children.Clear(); Columns(_header);
        var headings = _wide ? new[] { "", "Plugin", "Vendor", "Type" } : ["", "Plugin"];
        for (var i = 0; i < headings.Length; i++)
        {
            var heading = TextStyles.Text(headings[i], TextStyles.SecondaryCaption);
            _header.Children.Add(heading); Grid.SetColumn(heading, i);
        }
        _table.Visibility = matches.Count == 0 ? Visibility.Collapsed : Visibility.Visible;

        _list.Items.Clear();
        foreach (var group in matches.Take(RowLimit)) { _list.Items.Add(Row(group, shelf)); }
        if (animate) { PlayEntrance(); }
    }

    private string Extras(PluginShelfState shelf)
    {
        var surround = _groups.Count(g => g.Surround);
        var hidden = _groups.Count(g => shelf.IsHidden(g.Key));
        var parts = new List<string>();
        if (hidden > 0) { parts.Add($"{hidden} hidden"); }
        if (surround > 0) { parts.Add($"{surround} surround-only"); }
        return parts.Count == 0 ? string.Empty : $" · {string.Join(", ", parts)}";
    }

    private static string FilterNoun(string filter, int count) => filter switch
    {
        "Favorites" => count == 1 ? "favorite" : "favorites",
        "New" => count == 1 ? "new plugin" : "new plugins",
        "Hidden" => count == 1 ? "hidden plugin" : "hidden plugins",
        "Surround" => count == 1 ? "surround-only plugin" : "surround-only plugins",
        _ => count == 1 ? "plugin" : "plugins",
    };

    private ListViewItem Row(PluginGroup group, PluginShelfState shelf)
    {
        var grid = new Grid { ColumnSpacing = 12, Padding = new(0, 8, 0, 8) };
        Columns(grid);
        var favorite = shelf.IsFavorite(group.Key);
        var star = new Button
        {
            Content = new FontIcon { Glyph = favorite ? "" : "", FontSize = 14 },
            Width = 32, Height = 32, Padding = new(0), VerticalAlignment = VerticalAlignment.Center,
            Style = TextStyles.Get("QuietButtonStyle"),
        };
        if (favorite) { star.Foreground = (Brush)Application.Current.Resources["AccentTextFillColorPrimaryBrush"]; }
        AutomationProperties.SetName(star, favorite ? $"Remove {group.Name} from favorites" : $"Add {group.Name} to favorites");
        ToolTipService.SetToolTip(star, favorite ? "Remove from favorites" : "Favorite: keep at the top of Add effect");
        star.Click += (_, _) => PluginShelf.Update(state => state.WithFavorite(group.Key, !favorite));
        grid.Children.Add(star);

        var name = new StackPanel { VerticalAlignment = VerticalAlignment.Center, Spacing = 2 };
        var title = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        title.Children.Add(TextStyles.Text(group.Name, TextStyles.BodyStrong));
        if (shelf.IsNew(group.Key)) { title.Children.Add(Badge("New")); }
        if (shelf.IsHidden(group.Key)) { title.Children.Add(Badge("Hidden")); }
        name.Children.Add(title);
        var details = new List<string>();
        if (!_wide) { details.Add($"{group.Vendor} · {PluginLibrary.Category(group.SubCategories)}"); }
        if (group.Variants.Count > 1) { details.Add(string.Join(" · ", group.Variants.Select(v => v.Label))); }
        if (details.Count > 0) { name.Children.Add(TextStyles.Text(string.Join("  ·  ", details), TextStyles.SecondaryCaption)); }
        if (group.Variants.Select(v => PluginCatalog.CompatibilityLine(v.Entry, _compatibility)).FirstOrDefault(l => l is not null) is { } tested)
        {
            var line = TextStyles.Text(tested, TextStyles.SecondaryCaption, wrap: true);
            AutomationProperties.SetName(line, $"{group.Name}: {tested}");
            name.Children.Add(line);
        }
        grid.Children.Add(name); Grid.SetColumn(name, 1);
        if (_wide)
        {
            var cells = new[] { group.Vendor, PluginLibrary.Category(group.SubCategories) };
            for (var i = 0; i < cells.Length; i++)
            {
                var cell = TextStyles.Text(cells[i], TextStyles.SecondaryBody);
                cell.VerticalAlignment = VerticalAlignment.Center;
                ToolTipService.SetToolTip(cell, cells[i]);
                grid.Children.Add(cell); Grid.SetColumn(cell, i + 2);
            }
        }

        var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 4, VerticalAlignment = VerticalAlignment.Center, HorizontalAlignment = HorizontalAlignment.Right };
        actions.Children.Add(AddButton(group));
        actions.Children.Add(MoreButton(group));
        grid.Children.Add(actions); Grid.SetColumn(actions, _wide ? 4 : 2);
        return new ListViewItem { Content = grid, HorizontalContentAlignment = HorizontalAlignment.Stretch, Padding = new(12, 0, 16, 0), Margin = new(0), BorderBrush = new SolidColorBrush(Windows.UI.Color.FromArgb(24, 128, 128, 128)), BorderThickness = new(0, 1, 0, 0) };
    }

    /// <summary>"Add" adds the preferred build; a plugin with several builds offers the others in its drop-down.</summary>
    private FrameworkElement AddButton(PluginGroup group)
    {
        var preferred = group.Preferred;
        if (group.Variants.Count == 1)
        {
            var add = new Button { Content = "Add", MinWidth = 64 };
            AutomationProperties.SetName(add, $"Add {group.Name} to chain");
            add.Click += (_, _) => AddRequested?.Invoke(this, preferred.Entry);
            return add;
        }
        var menu = LazyMenu(menu =>
        {
            foreach (var variant in group.Variants)
            {
                var item = new MenuFlyoutItem { Text = $"Add {variant.Label}" + (variant == preferred ? " (default)" : string.Empty) };
                AutomationProperties.SetName(item, $"Add {group.Name} {variant.Label}");
                var chosen = variant;
                item.Click += (_, _) => AddRequested?.Invoke(this, chosen.Entry);
                menu.Items.Add(item);
            }
        });
        var split = new SplitButton { Content = "Add", Flyout = menu, MinWidth = 64 };
        AutomationProperties.SetName(split, $"Add {group.Name} to chain");
        ToolTipService.SetToolTip(split, $"Adds the {preferred.Label} build. The arrow lists the others.");
        split.Click += (_, _) => AddRequested?.Invoke(this, preferred.Entry);
        return split;
    }

    private FrameworkElement MoreButton(PluginGroup group)
    {
        var path = group.Preferred.Entry.Path;
        var more = new Button
        {
            Content = new FontIcon { Glyph = "", FontSize = 14 }, Flyout = LazyMenu(menu => FillMore(menu, group)),
            Width = 32, Height = 32, Padding = new(0), Style = TextStyles.Get("QuietButtonStyle"),
        };
        AutomationProperties.SetName(more, $"More for {group.Name}");
        ToolTipService.SetToolTip(more, Path.GetFileName(path));
        return more;
    }

    /// <summary>A menu filled as it opens: a row's menus cost nothing until used, and show the current state.</summary>
    private static MenuFlyout LazyMenu(Action<MenuFlyout> fill)
    {
        var menu = new MenuFlyout();
        menu.Opening += (_, _) => { menu.Items.Clear(); fill(menu); };
        return menu;
    }

    private static void FillMore(MenuFlyout menu, PluginGroup group)
    {
        var hidden = PluginShelf.State.IsHidden(group.Key);
        var hide = new MenuFlyoutItem
        {
            Text = hidden ? "Show in Add effect" : "Hide from Add effect",
            Icon = new FontIcon { Glyph = hidden ? "" : "" },
        };
        hide.Click += (_, _) => PluginShelf.Update(state => state.WithHidden(group.Key, !hidden));
        menu.Items.Add(hide);
        menu.Items.Add(new MenuFlyoutSeparator());
        var path = group.Preferred.Entry.Path;
        var show = new MenuFlyoutItem { Text = "Show file in File Explorer", Icon = new FontIcon { Glyph = "" } };
        show.Click += (_, _) => ShowInExplorer(path);
        menu.Items.Add(show);
        var copy = new MenuFlyoutItem { Text = "Copy file path", Icon = new FontIcon { Glyph = "" } };
        copy.Click += (_, _) =>
        {
            var package = new Windows.ApplicationModel.DataTransfer.DataPackage();
            package.SetText(path);
            try { Windows.ApplicationModel.DataTransfer.Clipboard.SetContent(package); }
            catch (Exception error) when (error is System.Runtime.InteropServices.COMException or UnauthorizedAccessException) { }
        };
        menu.Items.Add(copy);
    }

    private static Border Badge(string text) => new()
    {
        CornerRadius = new(4), Padding = new(6, 0, 6, 1), VerticalAlignment = VerticalAlignment.Center,
        Background = (Brush)Application.Current.Resources["SubtleFillColorSecondaryBrush"],
        Child = TextStyles.Text(text, TextStyles.Caption),
    };

    /// <summary>Opens File Explorer at a file, selected, or inside a folder.</summary>
    internal static void ShowInExplorer(string path, bool select = true)
    {
        try
        {
            // Explorer reads "/select," followed by a quoted path, not a quoted whole argument.
            var arguments = select ? $"/select,\"{path}\"" : $"\"{path}\"";
            System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo("explorer.exe", arguments) { UseShellExecute = false })?.Dispose();
        }
        catch (Exception error) when (error is System.ComponentModel.Win32Exception or InvalidOperationException) { }
    }

    /// <summary>
    /// Compact single-line segmented filter using the shared SegmentTrackStyle and
    /// CompactSegmentStyle so all five library shortcuts fit above the folder list
    /// while preserving UI Automation group + radio-button selection.
    /// </summary>
    private sealed class CompactFilterBar : UserControl
    {
        private readonly List<RadioButton> _buttons = [];
        private readonly string[] _items;
        private int _selectedIndex = -1;
        private bool _setting;

        public event EventHandler? SelectionChanged;

        public CompactFilterBar(string[] items)
        {
            _items = items;
            var group = $"PluginLibraryFilter{GetHashCode()}";
            var grid = new Grid { ColumnSpacing = 2 };
            for (var i = 0; i < items.Length; i++)
            {
                var index = i;
                var label = items[i];
                grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
                var button = new RadioButton
                {
                    Content = label,
                    GroupName = group,
                    Style = TextStyles.Get("CompactSegmentStyle"),
                    MinHeight = 28,
                };
                AutomationProperties.SetName(button, label);
                button.Checked += (_, _) => { if (!_setting) { SelectedIndex = index; } };
                Grid.SetColumn(button, i);
                grid.Children.Add(button);
                _buttons.Add(button);
            }
            Content = new Border { Style = TextStyles.Get("SegmentTrackStyle"), Child = grid };
            HorizontalAlignment = HorizontalAlignment.Left;
            IsTabStop = false;
        }

        public int SelectedIndex
        {
            get => _selectedIndex;
            set
            {
                var next = value < 0 || value >= _items.Length ? -1 : value;
                if (next == _selectedIndex) { return; }
                _selectedIndex = next;
                _setting = true;
                try { for (var i = 0; i < _buttons.Count; i++) { _buttons[i].IsChecked = i == next; } }
                finally { _setting = false; }
                SelectionChanged?.Invoke(this, EventArgs.Empty);
            }
        }

        protected override AutomationPeer OnCreateAutomationPeer() => new Peer(this);

        private sealed class Peer(CompactFilterBar owner) : FrameworkElementAutomationPeer(owner)
        {
            protected override AutomationControlType GetAutomationControlTypeCore() => AutomationControlType.Group;
            protected override string GetClassNameCore() => nameof(CompactFilterBar);
            protected override bool IsControlElementCore() => true;
        }
    }
}
