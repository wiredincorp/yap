using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;

namespace MicChain.App;

/// <summary>
/// The left pane of Add effect and the plugin library: "All", yap's built-in
/// effects, and each folder yap scans with how many plugins it holds. Selecting
/// one narrows the list beside it. Each folder's ⋯ menu rescans it, shows it in
/// File Explorer, or removes a folder the user added.
/// </summary>
public sealed class PluginFolderList : UserControl
{
    private readonly ListView _list = new()
    {
        SelectionMode = ListViewSelectionMode.Single, IsItemClickEnabled = false,
        ItemContainerTransitions = new Microsoft.UI.Xaml.Media.Animation.TransitionCollection(),
    };
    private string? _selected;
    private bool _updating;

    /// <summary>The chosen folder: a path, <see cref="PluginFilter.BuiltInFolder"/>, or <c>null</c> for all.</summary>
    public string? Selected
    {
        get => _selected;
        set
        {
            if (_selected == value) { return; }
            _selected = value;
            SelectCurrent();
        }
    }

    public event EventHandler? SelectionChanged;

    public PluginFolderList()
    {
        AutomationProperties.SetName(_list, "Plugin folders");
        AutomationProperties.SetAutomationId(_list, "PluginFolderList");
        var heading = TextStyles.Text("Folders", TextStyles.SecondaryCaption);
        heading.Margin = new(12, 4, 8, 4);
        var root = new Grid();
        root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        root.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        root.Children.Add(heading);
        root.Children.Add(_list); Grid.SetRow(_list, 1);
        Content = root;
        _list.SelectionChanged += (_, _) =>
        {
            if (_updating || _list.SelectedItem is not ListViewItem { Tag: var tag }) { return; }
            _selected = tag as string;
            SelectionChanged?.Invoke(this, EventArgs.Empty);
        };
    }

    /// <param name="counts">Plugins per folder, in the order of <paramref name="folders"/>.</param>
    /// <param name="builtIns">How many built-in effects to list, or <c>null</c> to leave them out.</param>
    public void Update(IReadOnlyList<PluginFolder> folders, IReadOnlyList<int> counts, int total, int? builtIns)
    {
        _updating = true;
        try
        {
            _list.Items.Clear();
            _list.Items.Add(Item(null, "All", null, total + (builtIns ?? 0), null));
            if (builtIns is { } count) { _list.Items.Add(Item(PluginFilter.BuiltInFolder, "Built-in", "yap's own effects", count, null)); }
            for (var i = 0; i < folders.Count; i++)
            {
                var folder = folders[i];
                var plugins = i < counts.Count ? counts[i] : 0;
                // A standard folder that is not installed says nothing; one the user added stays, marked.
                if (folder.Standard && !folder.Exists && plugins == 0) { continue; }
                var (name, location) = PluginFolders.Split(folder.Path);
                _list.Items.Add(Item(folder.Path, name, folder.Exists ? folder.Path : $"Not found: {folder.Path}", plugins, folder, location));
            }
            // A removed folder falls back to All.
            if (_selected is not null && !_list.Items.OfType<ListViewItem>().Any(i => (string?)i.Tag == _selected))
            {
                _selected = null;
                SelectionChanged?.Invoke(this, EventArgs.Empty);
            }
            SelectCurrent();
        }
        finally { _updating = false; }
    }

    private void SelectCurrent()
    {
        var was = _updating;
        _updating = true;
        try { _list.SelectedItem = _list.Items.OfType<ListViewItem>().FirstOrDefault(i => (string?)i.Tag == _selected); }
        finally { _updating = was; }
    }

    private static ListViewItem Item(string? tag, string label, string? detail, int count, PluginFolder? folder, string location = "")
    {
        var grid = new Grid { ColumnSpacing = 6, Padding = new(0, 6, 0, 6) };
        grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        grid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var glyph = tag is null ? "\uE8A9" : tag == PluginFilter.BuiltInFolder ? "\uE950" : folder is { Exists: false } ? "\uE7BA" : "\uE8B7";
        grid.Children.Add(new FontIcon { Glyph = glyph, FontSize = 14, VerticalAlignment = VerticalAlignment.Center, Opacity = 0.8 });
        var text = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
        text.Children.Add(TextStyles.Text(label, TextStyles.Body));
        if (folder is not null)
        {
            // Where it is, and whether the user added it or it is missing.
            var where = folder.Exists ? (folder.Standard ? location : $"{location} · added") : "Not found";
            if (where.Length > 0) { text.Children.Add(TextStyles.Text(where, TextStyles.TertiaryCaption)); }
        }
        grid.Children.Add(text); Grid.SetColumn(text, 1);
        var number = TextStyles.Text(count.ToString(System.Globalization.CultureInfo.CurrentCulture), TextStyles.SecondaryCaption);
        number.VerticalAlignment = VerticalAlignment.Center;
        grid.Children.Add(number); Grid.SetColumn(number, 2);
        var item = new ListViewItem
        {
            Content = grid, Tag = tag, HorizontalContentAlignment = HorizontalAlignment.Stretch, Padding = new(10, 0, 4, 0), MinHeight = 36,
        };
        AutomationProperties.SetName(item, $"{(folder is null ? label : PluginFolders.Label(folder.Path))}, {count} {(count == 1 ? "effect" : "effects")}" + (folder is { Exists: false } ? ", not found" : string.Empty));
        if (detail is not null) { ToolTipService.SetToolTip(item, detail); }
        if (folder is not null)
        {
            var menu = new MenuFlyout();
            menu.Opening += (_, _) => { menu.Items.Clear(); FillMenu(menu, folder); };
            item.ContextFlyout = menu;
            var more = new Button
            {
                Content = new FontIcon { Glyph = "\uE712", FontSize = 12 }, Width = 28, Height = 28, Padding = new(0),
                Style = TextStyles.Get("QuietButtonStyle"), VerticalAlignment = VerticalAlignment.Center, Flyout = menu,
            };
            AutomationProperties.SetName(more, $"More for {label}");
            grid.Children.Add(more); Grid.SetColumn(more, 3);
        }
        return item;
    }

    private static void FillMenu(MenuFlyout menu, PluginFolder folder)
    {
        var scanning = PluginFolderHost.Scanning;
        var rescan = new MenuFlyoutItem { Text = "Rescan this folder", Icon = new FontIcon { Glyph = "\uE72C" }, IsEnabled = !scanning && folder.Exists && PluginFolderHost.Rescan is not null };
        ToolTipService.SetToolTip(rescan, "Opens every plugin file in this folder again, each in its own process");
        rescan.Click += async (_, _) => { if (PluginFolderHost.Rescan is { } scan) { await scan(folder.Path); } };
        menu.Items.Add(rescan);
        var show = new MenuFlyoutItem { Text = "Show in File Explorer", Icon = new FontIcon { Glyph = "\uE838" }, IsEnabled = folder.Exists };
        show.Click += (_, _) => PluginLibraryView.ShowInExplorer(folder.Path, select: false);
        menu.Items.Add(show);
        if (!folder.Standard)
        {
            menu.Items.Add(new MenuFlyoutSeparator());
            var remove = new MenuFlyoutItem { Text = "Remove folder", Icon = new FontIcon { Glyph = "\uE74D" }, IsEnabled = !scanning && PluginFolderHost.RemoveFolder is not null };
            ToolTipService.SetToolTip(remove, "Stops scanning this folder. Its plugins leave the list; effects already in a chain keep working.");
            remove.Click += async (_, _) => { if (PluginFolderHost.RemoveFolder is { } removeFolder) { await removeFolder(folder.Path); } };
            menu.Items.Add(remove);
        }
    }
}

/// <summary>
/// Dropdowns that narrow a list of effects: type (built-in, VST3, VST2,
/// favorites, recently used), vendor and category, and the folder when the
/// folder pane is folded away in a narrow window. "Clear" appears once any is set.
/// </summary>
public sealed class PluginFilterBar : UserControl
{
    private readonly ComboBox _source = new() { MinWidth = 120 };
    private readonly ComboBox _vendor = new() { MinWidth = 140, MaxWidth = 240 };
    private readonly ComboBox _category = new() { MinWidth = 140, MaxWidth = 220 };
    private readonly ComboBox _folder = new() { MinWidth = 140, MaxWidth = 240, Visibility = Visibility.Collapsed };
    private readonly HyperlinkButton _clear = new() { Content = "Clear filters", Padding = new(6, 4, 6, 4), Visibility = Visibility.Collapsed };
    private IReadOnlyList<string> _vendors = [];
    private IReadOnlyList<string> _categories = [];
    private IReadOnlyList<(string? Tag, string Label)> _folders = [(null, "All folders")];
    private readonly IReadOnlyList<(EffectSource Source, string Label)> _sources;
    private bool _updating;

    public event EventHandler? Changed;

    /// <param name="builtIns">Whether built-in effects are in the list, so "Built-in" is offered.</param>
    /// <param name="plugins">Whether plugins are in the list, so VST3, VST2, favorites and recent are offered.</param>
    /// <param name="shortcuts">Whether to offer favorites and recently used; the library has its own filter for them.</param>
    public PluginFilterBar(bool builtIns = true, bool plugins = true, bool shortcuts = true)
    {
        _sources = PluginFilter.Sources.Where(s => s.Source switch
        {
            EffectSource.All => true,
            EffectSource.BuiltIn => builtIns && plugins,
            EffectSource.Favorites or EffectSource.Recent => plugins && shortcuts,
            _ => plugins,
        }).ToList();
        foreach (var (_, label) in _sources) { _source.Items.Add(label); }
        _source.SelectedIndex = 0;
        _source.Visibility = _sources.Count > 1 ? Visibility.Visible : Visibility.Collapsed;
        AutomationProperties.SetName(_source, "Show");
        AutomationProperties.SetName(_vendor, "Vendor");
        AutomationProperties.SetName(_category, "Category");
        AutomationProperties.SetName(_folder, "Folder");
        AutomationProperties.SetAutomationId(_source, "EffectSourceFilter");
        AutomationProperties.SetAutomationId(_vendor, "EffectVendorFilter");
        AutomationProperties.SetAutomationId(_category, "EffectCategoryFilter");
        AutomationProperties.SetAutomationId(_folder, "EffectFolderFilter");
        Fill(_vendor, "All vendors", _vendors, null);
        Fill(_category, "All categories", _categories, null);
        FillFolders(null);
        foreach (var combo in new[] { _source, _vendor, _category, _folder })
        {
            combo.SelectionChanged += (_, _) => { if (!_updating) { Raise(); } };
        }
        _clear.Click += (_, _) => Clear();
        Content = new FlowPanel { Spacing = 8, LineSpacing = 6, Children = { _folder, _source, _vendor, _category, _clear } };
    }

    /// <summary>Shows the folder dropdown, for a window too narrow for the folder pane.</summary>
    public bool ShowFolder
    {
        get => _folder.Visibility == Visibility.Visible;
        set => _folder.Visibility = value ? Visibility.Visible : Visibility.Collapsed;
    }

    public EffectFilter Filter => new(
        _folders.ElementAtOrDefault(Math.Max(0, _folder.SelectedIndex)).Tag,
        _sources[Math.Max(0, _source.SelectedIndex)].Source,
        _vendor.SelectedIndex > 0 ? _vendors[_vendor.SelectedIndex - 1] : null,
        _category.SelectedIndex > 0 ? _categories[_category.SelectedIndex - 1] : null);

    /// <summary>The folder, chosen in the pane beside the list or here.</summary>
    public string? Folder
    {
        get => Filter.Folder;
        set
        {
            var index = Math.Max(0, _folders.ToList().FindIndex(f => f.Tag == value));
            if (_folder.SelectedIndex == index) { return; }
            _updating = true;
            try { _folder.SelectedIndex = index; }
            finally { _updating = false; }
            UpdateClear();
        }
    }

    /// <summary>New vendors, categories and folders after a scan; a choice that is still offered stays chosen.</summary>
    public void SetOptions(IReadOnlyList<string> vendors, IReadOnlyList<string> categories, IReadOnlyList<(string? Tag, string Label)> folders)
    {
        var before = Filter;
        _updating = true;
        try
        {
            _vendors = vendors;
            _categories = categories;
            _folders = [(null, "All folders"), .. folders];
            Fill(_vendor, "All vendors", _vendors, before.Vendor);
            Fill(_category, "All categories", _categories, before.Category);
            FillFolders(before.Folder);
            _vendor.Visibility = _vendors.Count > 1 ? Visibility.Visible : Visibility.Collapsed;
            _category.Visibility = _categories.Count > 1 ? Visibility.Visible : Visibility.Collapsed;
        }
        finally { _updating = false; }
        if (Filter != before) { Raise(); } else { UpdateClear(); }
    }

    public void Clear()
    {
        var before = Filter;
        _updating = true;
        try { _source.SelectedIndex = 0; _vendor.SelectedIndex = 0; _category.SelectedIndex = 0; _folder.SelectedIndex = 0; }
        finally { _updating = false; }
        if (Filter != before) { Raise(); }
    }

    private void Raise()
    {
        UpdateClear();
        Changed?.Invoke(this, EventArgs.Empty);
    }

    private void UpdateClear() => _clear.Visibility = Filter.IsDefault ? Visibility.Collapsed : Visibility.Visible;

    private static void Fill(ComboBox combo, string any, IReadOnlyList<string> options, string? keep)
    {
        combo.Items.Clear();
        combo.Items.Add(any);
        foreach (var option in options) { combo.Items.Add(option); }
        var index = keep is null ? -1 : options.ToList().FindIndex(o => string.Equals(o, keep, StringComparison.CurrentCultureIgnoreCase));
        combo.SelectedIndex = index + 1;
    }

    private void FillFolders(string? keep)
    {
        _folder.Items.Clear();
        foreach (var (_, label) in _folders) { _folder.Items.Add(label); }
        _folder.SelectedIndex = Math.Max(0, _folders.ToList().FindIndex(f => f.Tag == keep));
    }
}
