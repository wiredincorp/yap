using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;

namespace MicChain.App;

/// <summary>The scanned plugin library: searchable, one row per effect, with problems apart.</summary>
public sealed class PluginLibraryView : UserControl
{
    private readonly TextBox _search = new() { PlaceholderText = "Search by name, vendor or type", MinWidth = 260 };
    private readonly ListView _list = new() { SelectionMode = ListViewSelectionMode.None, IsItemClickEnabled = false };
    private readonly TextBlock _summary = TextStyles.Text("", TextStyles.SecondaryBody, wrap: true);
    private readonly StackPanel _problems = new() { Spacing = 8 };
    private readonly Expander _problemsExpander = new() { HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch, Visibility = Visibility.Collapsed };
    // Column headings and rows share 16 px side padding inside the table card.
    private readonly Grid _header = new() { ColumnSpacing = 16, Padding = new(16, 12, 16, 8) };
    private readonly Border _table = TextStyles.Card();
    private IReadOnlyList<PluginCatalogEntry> _entries = [];
    private double _width = 900;

    public event EventHandler<PluginCatalogEntry>? AddRequested;

    public PluginLibraryView()
    {
        AutomationProperties.SetName(_search, "Search plugins");
        AutomationProperties.SetAutomationId(_list, "PluginLibrary");
        var root = new StackPanel { Spacing = 12 };
        var toolbar = new Grid { ColumnSpacing = 12 };
        toolbar.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star), MaxWidth = 420 });
        toolbar.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        _summary.VerticalAlignment = VerticalAlignment.Center;
        toolbar.Children.Add(_search);
        toolbar.Children.Add(_summary); Grid.SetColumn(_summary, 1);
        root.Children.Add(toolbar);
        var table = new StackPanel();
        table.Children.Add(_header);
        table.Children.Add(_list);
        _table.Padding = new(0, 0, 0, 4);
        _table.Child = table;
        root.Children.Add(_table);
        _problemsExpander.Content = _problems;
        root.Children.Add(_problemsExpander);
        Content = root;
        _search.TextChanged += (_, _) => Render();
        SizeChanged += (_, e) => { if (Math.Abs(e.NewSize.Width - _width) > 40) { _width = e.NewSize.Width; Render(); } };
        Render();
    }

    public void SetEntries(IReadOnlyList<PluginCatalogEntry> entries) { _entries = entries; Render(); }

    public void SetProblems(IReadOnlyList<string> problems)
    {
        _problems.Children.Clear();
        foreach (var problem in problems)
        {
            var line = TextStyles.Text(problem, TextStyles.SecondaryCaption, wrap: true);
            line.IsTextSelectionEnabled = true;
            _problems.Children.Add(line);
        }
        _problemsExpander.Header = problems.Count == 1 ? "1 plugin file could not be read" : $"{problems.Count} plugin files could not be read";
        _problemsExpander.Visibility = problems.Count == 0 ? Visibility.Collapsed : Visibility.Visible;
    }

    private bool Wide => _width >= 760;

    private void Columns(Grid grid)
    {
        grid.ColumnDefinitions.Clear();
        grid.ColumnDefinitions.Add(new() { Width = new(2, GridUnitType.Star) });
        if (Wide)
        {
            grid.ColumnDefinitions.Add(new() { Width = new(1.2, GridUnitType.Star) });
            grid.ColumnDefinitions.Add(new() { Width = new(1.2, GridUnitType.Star) });
            grid.ColumnDefinitions.Add(new() { Width = new(1.6, GridUnitType.Star) });
        }
        // Reserve the same action width in headings and rows so star columns align.
        grid.ColumnDefinitions.Add(new() { Width = new(112) });
    }

    private void Render()
    {
        var words = _search.Text.Split(' ', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
        var matches = _entries
            .DistinctBy(e => (e.Path, e.ClassId))
            .Where(e => words.All(w => $"{e.Name} {e.Vendor} {e.SubCategories} {Path.GetFileName(e.Path)}".Contains(w, StringComparison.CurrentCultureIgnoreCase)))
            .OrderBy(e => e.Name, StringComparer.CurrentCultureIgnoreCase)
            .ToList();
        _summary.Text = _entries.Count == 0
            ? "No plugins scanned yet. Scan to find installed VST3 effects."
            : words.Length == 0 ? $"{_entries.Count} effects" : $"{matches.Count} of {_entries.Count} effects";

        _header.Children.Clear(); Columns(_header);
        var headings = Wide ? new[] { "Name", "Vendor", "Type", "File" } : ["Effect"];
        for (var i = 0; i < headings.Length; i++)
        {
            var heading = TextStyles.Text(headings[i], TextStyles.SecondaryCaption);
            _header.Children.Add(heading); Grid.SetColumn(heading, i);
        }
        _table.Visibility = matches.Count == 0 ? Visibility.Collapsed : Visibility.Visible;

        _list.Items.Clear();
        foreach (var entry in matches.Take(500)) { _list.Items.Add(Row(entry)); }
    }

    private ListViewItem Row(PluginCatalogEntry entry)
    {
        var grid = new Grid { ColumnSpacing = 16, Padding = new(0, 8, 0, 8) };
        Columns(grid);
        var name = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
        name.Children.Add(TextStyles.Text(entry.Name, TextStyles.BodyStrong));
        if (!Wide) { name.Children.Add(TextStyles.Text($"{entry.Vendor} · {Category(entry.SubCategories)}", TextStyles.SecondaryCaption)); }
        grid.Children.Add(name);
        if (Wide)
        {
            var cells = new[] { entry.Vendor, Category(entry.SubCategories), Path.GetFileName(entry.Path) };
            for (var i = 0; i < cells.Length; i++)
            {
                var cell = TextStyles.Text(cells[i], TextStyles.SecondaryBody);
                cell.VerticalAlignment = VerticalAlignment.Center;
                ToolTipService.SetToolTip(cell, i == 2 ? entry.Path : cells[i]);
                grid.Children.Add(cell); Grid.SetColumn(cell, i + 1);
            }
        }
        var add = new Button { Content = "Add to chain", VerticalAlignment = VerticalAlignment.Center, HorizontalAlignment = HorizontalAlignment.Stretch };
        AutomationProperties.SetName(add, $"Add {entry.Name} to chain");
        add.Click += (_, _) => AddRequested?.Invoke(this, entry);
        grid.Children.Add(add); Grid.SetColumn(add, Wide ? 4 : 1);
        // Thin dividers between rows, as in Windows 11 lists inside a card.
        return new ListViewItem { Content = grid, HorizontalContentAlignment = HorizontalAlignment.Stretch, Padding = new(16, 0, 16, 0), Margin = new(0), BorderBrush = new SolidColorBrush(Windows.UI.Color.FromArgb(24, 128, 128, 128)), BorderThickness = new(0, 1, 0, 0) };
    }

    private static string Category(string subCategories)
    {
        var parts = subCategories.Split('|', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries)
            .Where(p => !p.Equals("Fx", StringComparison.OrdinalIgnoreCase)).ToList();
        return parts.Count == 0 ? "Effect" : string.Join(" · ", parts.Take(2));
    }
}
