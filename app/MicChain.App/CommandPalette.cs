using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Windows.System;

namespace MicChain.App;

/// <summary>The result template keeps shortcuts, subtitles and category tags visually distinct.</summary>
public sealed record PaletteResult(Command Action)
{
    public string Shortcut => IsShortcut(Action.Detail) ? Action.Detail : "";
    public string Subtitle => Shortcut.Length > 0 ? Action.Section : Action.Detail;
    public string Category => Shortcut.Length > 0 ? "" : Action.Section;
    public Visibility SubtitleVisibility => Subtitle.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
    public Visibility ShortcutVisibility => Shortcut.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
    public Visibility CategoryVisibility => Category.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
    public string AccessibleName => string.Join(", ",
        new[] { Action.Title, Subtitle, Category, Shortcut }.Where(part => part.Length > 0));

    public static bool IsShortcut(string detail) =>
        detail.StartsWith("Ctrl+", StringComparison.Ordinal)
        || detail.StartsWith("Alt+", StringComparison.Ordinal)
        || detail.StartsWith("Shift+", StringComparison.Ordinal);
}

/// <summary>Ctrl+K searches yap without moving focus out of the search box as the selection moves.</summary>
public sealed class CommandPalette : Grid
{
    private const int MaxRows = 7;
    private readonly TextBox _search = new()
    {
        PlaceholderText = "Search yap",
        MinHeight = 40, CornerRadius = new(8), Padding = new(36, 6, 8, 6),
        VerticalContentAlignment = VerticalAlignment.Center,
    };
    private readonly ListView _results = new()
    {
        SelectionMode = ListViewSelectionMode.Single, IsItemClickEnabled = true, IsSwipeEnabled = false,
        Padding = new(0), ItemContainerTransitions = new Microsoft.UI.Xaml.Media.Animation.TransitionCollection(),
    };
    private readonly TextBlock _hint = TextStyles.Text("↑↓ Move  ·  Enter Run  ·  Esc Close", TextStyles.SecondaryCaption);
    private readonly TextBlock _empty = TextStyles.Text("No matches. Try another search.", TextStyles.SecondaryBody, wrap: true);
    private readonly Border _card;
    private readonly Border _scrim = new() { Background = new SolidColorBrush(Windows.UI.Color.FromArgb(148, 0, 0, 0)) };
    private IReadOnlyList<Command> _commands = [];
    private PaletteResult[] _shown = [];
    private string? _renderedQuery;
    private FrameworkElement? _restoreFocus;
    private int _revision;
    private int _pageRows = 1;
    private double _rowHeight;
    private bool _covering;

    public CommandPalette()
    {
        Visibility = Visibility.Collapsed;
        TabFocusNavigation = KeyboardNavigationMode.Cycle;
        _scrim.Tapped += (_, e) => { e.Handled = true; Close(); };
        Children.Add(_scrim);

        AutomationProperties.SetName(_search, "Search yap");
        AutomationProperties.SetAutomationId(_search, "PaletteSearch");
        _search.TextChanged += (_, _) => Render();
        _search.PreviewKeyDown += OnSearchKey;
        _results.ItemClick += (_, e) => Run(e.ClickedItem as PaletteResult);
        _results.PreviewKeyDown += OnResultsKey;
        AutomationProperties.SetName(_results, "Results");
        AutomationProperties.SetAutomationId(_results, "PaletteResults");
        AutomationProperties.SetLiveSetting(_empty, Microsoft.UI.Xaml.Automation.Peers.AutomationLiveSetting.Polite);
        _empty.Margin = new(8, 12, 8, 12);
        _hint.Margin = new(4, 0, 4, 0);

        var searchBar = new Grid();
        searchBar.Children.Add(_search);
        searchBar.Children.Add(new FontIcon
        {
            Glyph = "\uE721", FontSize = 16, IsHitTestVisible = false,
            Style = TextStyles.Get("TertiaryIconStyle"),
            HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Center,
            Margin = new(12, 0, 0, 0),
        });
        var body = new Grid { RowSpacing = 8 };
        body.RowDefinitions.Add(new() { Height = GridLength.Auto });
        body.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        body.RowDefinitions.Add(new() { Height = GridLength.Auto });
        body.Children.Add(searchBar);
        body.Children.Add(_results); SetRow(_results, 1);
        body.Children.Add(_empty); SetRow(_empty, 1);
        body.Children.Add(_hint); SetRow(_hint, 2);
        _card = new Border
        {
            Child = body, Padding = new(12), CornerRadius = new(14), BorderThickness = new(0),
            BorderBrush = (Brush)Application.Current.Resources["GlassStrokeBrush"],
            MaxWidth = 600, HorizontalAlignment = HorizontalAlignment.Stretch, VerticalAlignment = VerticalAlignment.Top,
            TabFocusNavigation = KeyboardNavigationMode.Cycle,
        };
        AutomationProperties.SetName(_card, "Command palette");
        _card.PreviewKeyDown += (_, e) =>
        {
            if (e.Key == VirtualKey.Escape) { e.Handled = true; Close(); }
        };
        Children.Add(_card);
        SizeChanged += (_, e) => FitResults(e.NewSize.Height);
        _search.SizeChanged += (_, _) => FitResults(ActualHeight);
        _hint.SizeChanged += (_, _) => FitResults(ActualHeight);
    }

    // Reserve the header and keyboard hints before allocating whole result rows.
    // Measure both text styles so large Windows text also fits the item container.
    private void FitResults(double height)
    {
        if (height <= 0) { return; }
        if (_rowHeight <= 0) { SizeRows(); }
        var chrome = Math.Max(40, _search.ActualHeight) + Math.Max(16, _hint.ActualHeight) + 24 + 16;
        var maxTop = Math.Max(12, height - chrome - _rowHeight - 12);
        var top = Math.Min(Math.Clamp(height * 0.14, 56, 116), maxTop);
        _card.Margin = new(12, top, 12, 12);
        var room = Math.Max(0, height - top - 12 - chrome);
        _pageRows = Math.Clamp((int)Math.Floor(room / _rowHeight), 1, MaxRows);
        _results.MaxHeight = _pageRows * _rowHeight;
    }

    private void SizeRows()
    {
        static double Line(string style)
        {
            var sample = TextStyles.Text("Ag", style);
            sample.Measure(new(double.PositiveInfinity, double.PositiveInfinity));
            return sample.DesiredSize.Height;
        }
        var height = Math.Max(52, Math.Ceiling(Line(TextStyles.BodyStrong) + Line(TextStyles.SecondaryCaption)) + 12);
        if (height == _rowHeight) { return; }
        _rowHeight = height;
        var style = new Style(typeof(ListViewItem))
        {
            Setters =
            {
                new Setter(MinHeightProperty, height),
                new Setter(HeightProperty, height),
                new Setter(MarginProperty, new Thickness(0)),
                new Setter(Control.PaddingProperty, new Thickness(12, 0, 12, 0)),
                new Setter(Control.HorizontalContentAlignmentProperty, HorizontalAlignment.Stretch),
                new Setter(Control.VerticalContentAlignmentProperty, VerticalAlignment.Center),
            },
        };
        if (Application.Current.Resources.TryGetValue("DefaultListViewItemStyle", out var baseStyle) && baseStyle is Style defaultStyle)
        {
            style.BasedOn = defaultStyle;
        }
        _results.ItemContainerStyle = style;
    }

    public bool IsOpen { get; private set; }
    /// <summary>True while open or fading out, so title bar passthrough stays blocked until hidden.</summary>
    public bool IsCovering => IsOpen || Visibility == Visibility.Visible;
    internal Control? FocusFallback { get; set; }
    internal DataTemplate ResultTemplate { set => _results.ItemTemplate = value; }
    public Brush? CardBackground { get => _card.Background; set => _card.Background = value; }
    public Thickness CardBorderThickness { get => _card.BorderThickness; set => _card.BorderThickness = value; }
    public Brush? ScrimBackground { get => _scrim.Background; set => _scrim.Background = value; }
    public event EventHandler<bool>? OpenChanged;

    public void Open(IReadOnlyList<Command> commands)
    {
        if (IsOpen) { return; }
        var revision = ++_revision;
        _commands = commands;
        var focused = XamlRoot is { } root ? FocusManager.GetFocusedElement(root) as FrameworkElement : null;
        if (focused is not null && !IsDescendant(focused, this)) { _restoreFocus = focused; }
        SizeRows();
        if (Parent is FrameworkElement host) { FitResults(host.ActualHeight); }
        _search.Text = string.Empty;
        IsOpen = true;
        Visibility = Visibility.Visible;
        if (!_covering) { _covering = true; OpenChanged?.Invoke(this, true); }
        Render();
        Motion.Enter(_scrim, dy: 0, duration: Motion.Fast);
        Motion.Enter(_card, dy: -6, duration: Motion.Fast);
        if (!_search.Focus(FocusState.Programmatic))
        {
            DispatcherQueue.TryEnqueue(() =>
            {
                if (IsOpen && revision == _revision) { _search.Focus(FocusState.Programmatic); }
            });
        }
    }

    public void Close(bool restoreFocus = true)
    {
        if (!IsOpen) { return; }
        var revision = ++_revision;
        IsOpen = false;
        _commands = [];
        _shown = [];
        _renderedQuery = null;
        if (restoreFocus && !(_restoreFocus is { IsLoaded: true } target && target.Focus(FocusState.Programmatic)))
        {
            FocusFallback?.Focus(FocusState.Programmatic);
        }
        _restoreFocus = null;
        // Keep the scrim hit-testable through the fade. An old exit must never
        // collapse a newer opening or resume a plugin underneath it.
        Motion.Exit(_scrim, null);
        Motion.Exit(_card, () =>
        {
            if (revision != _revision) { return; }
            Visibility = Visibility.Collapsed;
            _results.ItemsSource = null;
            _covering = false;
            OpenChanged?.Invoke(this, false);
        }, dy: -4);
    }

    private void Render()
    {
        if (!IsOpen || _renderedQuery == _search.Text) { return; }
        _renderedQuery = _search.Text;
        _shown = CommandSearch.Find(_commands, _renderedQuery).Select(command => new PaletteResult(command)).ToArray();
        _results.ItemsSource = _shown;
        _results.Visibility = _shown.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
        _empty.Visibility = _shown.Length > 0 ? Visibility.Collapsed : Visibility.Visible;
        if (_shown.Length == 0) { return; }
        _results.SelectedIndex = 0;
        _results.ScrollIntoView(_shown[0], ScrollIntoViewAlignment.Leading);
    }

    private PaletteResult? SelectedResult =>
        _results.SelectedIndex is >= 0 and var index && index < _shown.Length
            ? _shown[index]
            : _results.SelectedItem as PaletteResult;

    private void OnSearchKey(object sender, KeyRoutedEventArgs e)
    {
        switch (e.Key)
        {
            case VirtualKey.Down: Move(1); break;
            case VirtualKey.Up: Move(-1); break;
            case VirtualKey.PageDown: Move(Math.Max(1, _pageRows)); break;
            case VirtualKey.PageUp: Move(-Math.Max(1, _pageRows)); break;
            case VirtualKey.Enter:
                // TextChanged can trail a fast Enter.
                Render();
                Run(SelectedResult);
                break;
            default: return;
        }
        e.Handled = true;
    }

    private void OnResultsKey(object sender, KeyRoutedEventArgs e)
    {
        if (e.Key == VirtualKey.Enter)
        {
            Run(SelectedResult);
            e.Handled = true;
        }
        else if (e.Key == VirtualKey.Back)
        {
            _search.Focus(FocusState.Keyboard);
            e.Handled = true;
        }
    }

    private void Move(int step)
    {
        Render();
        if (_shown.Length == 0) { return; }
        var current = _results.SelectedIndex < 0 ? 0 : _results.SelectedIndex;
        var index = Math.Clamp(current + step, 0, _shown.Length - 1);
        _results.SelectedIndex = index;
        _results.ScrollIntoView(_shown[index]);
    }

    private void Run(PaletteResult? result)
    {
        if (!IsOpen || result is null) { return; }
        Close();
        DispatcherQueue.TryEnqueue(() => result.Action.Run());
    }

    private static bool IsDescendant(DependencyObject element, DependencyObject ancestor)
    {
        for (var current = element; current is not null; current = VisualTreeHelper.GetParent(current))
        {
            if (ReferenceEquals(current, ancestor)) { return true; }
        }
        return false;
    }
}
