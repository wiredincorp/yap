using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;

namespace MicChain.App;

/// <summary>
/// Ctrl+K: one search box over everything yap can do. Type, move with the
/// arrow keys, press Enter; Esc or a click outside closes it.
/// </summary>
public sealed class CommandPalette : Grid
{
    private readonly TextBox _search = new()
    {
        PlaceholderText = "Search effects, plugins, presets, devices and settings",
        Height = 40, VerticalContentAlignment = VerticalAlignment.Center,
    };
    private readonly ListView _results = new()
    {
        SelectionMode = ListViewSelectionMode.Single, IsItemClickEnabled = true,
        MaxHeight = ResultsHeight, Padding = new(0, 4, 0, 4),
    };
    /// <summary>
    /// About six and a half rows: a short list, with the half row showing that
    /// it scrolls.
    /// </summary>
    private const double ResultsHeight = 312;
    /// <summary>A result row with a title and a detail line.</summary>
    private const double RowHeight = 47;
    /// <summary>Two rows, the least the results shrink to.</summary>
    private const double MinResultsHeight = 96;
    /// <summary>The card's search box, hint, padding and spacing around the results.</summary>
    private const double CardChrome = 96;
    /// <summary>The share of the window the whole card may take, so it never nearly fills a short window.</summary>
    private const double MaxCardShare = 0.6;
    private readonly TextBlock _empty = TextStyles.Text("", TextStyles.SecondaryBody, wrap: true);
    private readonly Border _card;
    private readonly Border _scrim = new() { Background = new SolidColorBrush(Windows.UI.Color.FromArgb(0x7A, 0, 0, 0)) };
    private IReadOnlyList<Command> _commands = [];
    private IReadOnlyList<Command> _shown = [];
    private string? _renderedQuery;
    private FrameworkElement? _restoreFocus;

    public CommandPalette()
    {
        Visibility = Visibility.Collapsed;
        _scrim.Tapped += (_, _) => Close();
        Children.Add(_scrim);

        AutomationProperties.SetName(_search, "Search yap");
        _search.TextChanged += (_, _) => Render();
        _search.KeyDown += OnSearchKey;
        _results.ItemClick += (_, e) => Run(_shown.ElementAtOrDefault(_results.Items.IndexOf(e.ClickedItem)));
        AutomationProperties.SetName(_results, "Results");
        _empty.Margin = new(12, 12, 12, 12);

        var hint = TextStyles.Text("↑↓ to move · Enter to run · Esc to close", TextStyles.TertiaryCaption);
        hint.Margin = new(4, 0, 4, 0);
        var body = new StackPanel { Spacing = 8 };
        body.Children.Add(_search);
        body.Children.Add(_results);
        body.Children.Add(_empty);
        body.Children.Add(hint);
        _card = new Border
        {
            Child = body, Padding = new(12), CornerRadius = new(14), BorderThickness = new(1),
            BorderBrush = (Brush)Application.Current.Resources["GlassStrokeBrush"],
            MaxWidth = 600, Margin = new(16, 72, 16, 16),
            HorizontalAlignment = HorizontalAlignment.Stretch, VerticalAlignment = VerticalAlignment.Top,
        };
        Children.Add(_card);
        SizeChanged += (_, e) => FitResults(e.NewSize.Height);
    }

    /// <summary>Caps the results at <see cref="ResultsHeight"/> or less on a short window; they scroll beyond that.</summary>
    private void FitResults(double height)
    {
        var room = height * MaxCardShare - CardChrome;
        _results.MaxHeight = Math.Clamp(room, MinResultsHeight, ResultsHeight);
    }

    public bool IsOpen => Visibility == Visibility.Visible;

    /// <summary>The dialog card's fill, kept the same as yap's other dialogs.</summary>
    public Brush? CardBackground { get => _card.Background; set => _card.Background = value; }

    /// <summary>The dimming behind the card, the same as behind yap's other dialogs.</summary>
    public Brush? ScrimBackground { get => _scrim.Background; set => _scrim.Background = value; }

    public event EventHandler<bool>? OpenChanged;

    public void Open(IReadOnlyList<Command> commands)
    {
        _commands = commands;
        _restoreFocus ??= FocusManager.GetFocusedElement(XamlRoot) as FrameworkElement;
        _search.Text = string.Empty;
        Render();
        if (!IsOpen) { Visibility = Visibility.Visible; OpenChanged?.Invoke(this, true); }
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
        {
            if (IsOpen) { _search.Focus(FocusState.Programmatic); }
        });
    }

    public void Close(bool restoreFocus = true)
    {
        if (!IsOpen) { return; }
        Visibility = Visibility.Collapsed;
        _commands = _shown = [];
        _results.Items.Clear();
        OpenChanged?.Invoke(this, false);
        if (restoreFocus) { _restoreFocus?.Focus(FocusState.Programmatic); }
        _restoreFocus = null;
    }

    private void Render()
    {
        _renderedQuery = _search.Text;
        _shown = CommandSearch.Find(_commands, _search.Text);
        _results.Items.Clear();
        foreach (var command in _shown) { _results.Items.Add(Row(command)); }
        _results.SelectedIndex = _shown.Count > 0 ? 0 : -1;
        _results.Visibility = _shown.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        _empty.Text = $"Nothing matches “{_search.Text.Trim()}”.";
        _empty.Visibility = _shown.Count > 0 ? Visibility.Collapsed : Visibility.Visible;
    }

    private static Grid Row(Command command)
    {
        var row = new Grid { ColumnSpacing = 12, Padding = new(4, 6, 4, 6) };
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var icon = new FontIcon { Glyph = command.Glyph, FontSize = 16, Width = 20, VerticalAlignment = VerticalAlignment.Center };
        row.Children.Add(icon);
        var text = new StackPanel { Spacing = 0, VerticalAlignment = VerticalAlignment.Center };
        text.Children.Add(TextStyles.Text(command.Title, TextStyles.Body));
        if (command.Detail.Length > 0) { text.Children.Add(TextStyles.Text(command.Detail, TextStyles.SecondaryCaption)); }
        row.Children.Add(text); SetColumn(text, 1);
        var section = TextStyles.Text(command.Section, TextStyles.TertiaryCaption);
        section.VerticalAlignment = VerticalAlignment.Center;
        row.Children.Add(section); SetColumn(section, 2);
        AutomationProperties.SetName(row, $"{command.Title}, {command.Section}");
        return row;
    }

    private void OnSearchKey(object sender, KeyRoutedEventArgs e)
    {
        switch (e.Key)
        {
            case Windows.System.VirtualKey.Down: Move(1); e.Handled = true; break;
            case Windows.System.VirtualKey.Up: Move(-1); e.Handled = true; break;
            case Windows.System.VirtualKey.PageDown: Move(PageRows); e.Handled = true; break;
            case Windows.System.VirtualKey.PageUp: Move(-PageRows); e.Handled = true; break;
            case Windows.System.VirtualKey.Enter:
                // TextChanged comes after the key: a quick "comp⏎" must not run the old first row.
                if (_renderedQuery != _search.Text) { Render(); }
                Run(_shown.ElementAtOrDefault(_results.SelectedIndex)); e.Handled = true; break;
            case Windows.System.VirtualKey.Escape: Close(); e.Handled = true; break;
        }
    }

    /// <summary>Page Up and Page Down move by about the rows that are visible.</summary>
    private int PageRows => Math.Max(1, (int)(_results.MaxHeight / RowHeight) - 1);

    private void Move(int step)
    {
        if (_renderedQuery != _search.Text) { Render(); }
        if (_shown.Count == 0) { return; }
        var index = Math.Clamp(_results.SelectedIndex + step, 0, _shown.Count - 1);
        _results.SelectedIndex = index;
        _results.ScrollIntoView(_results.Items[index]);
    }

    private void Run(Command? command)
    {
        if (command is null) { return; }
        // Closed first, focus back where it was; what the command opens takes it from there.
        Close();
        DispatcherQueue.TryEnqueue(() => command.Run());
    }
}
