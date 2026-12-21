using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;

namespace MicChain.App;

/// <summary>What the chain editor needs from the engine to show and edit a plugin.</summary>
public interface IPluginBridge
{
    /// <summary>The app window plugin editors are embedded in.</summary>
    nint WindowHandle { get; }
    Task<PluginEditorSize> EmbedEditorAsync(string id, int x, int y);
    Task PlaceEditorAsync(string id, int x, int y, Windows.Foundation.Rect clip, bool visible);
    Task<PluginEditorSize> ResizeEditorAsync(string id, int width, int height);
    Task<IReadOnlyList<PluginParameter>> ParametersAsync(string id);
    Task<string> SetParameterAsync(string id, uint parameter, double value);
    Task OpenEditorAsync(string id);
    Task CloseEditorAsync(string id);
    /// <summary>Closes the plugin's editor only if it is embedded in the app.</summary>
    Task CloseEmbeddedEditorAsync(string id);
}

/// <summary>
/// yap's own controls for a hosted plugin. Each parameter gets the control
/// that suits it (see <see cref="PluginParameterKinds"/>): a switch for on/off,
/// a dropdown listing every named choice (key, scale, mode), and a slider for
/// anything continuous. Parameters are grouped under the plugin's units when
/// it describes them, and the search matches names, groups and choices.
/// Values follow edits made in the plugin's own window, and edits here show up
/// there. A dot marks a parameter that is not at its default; double-click a
/// row, or use its menu, to reset it, and "Changed" lists only those.
/// </summary>
public sealed class PluginControlsView : UserControl
{
    /// <summary>Parameters shown at once; the search finds the rest.</summary>
    private const int MaxShown = 96;
    /// <summary>Two columns of rows from this width.</summary>
    private const double TwoColumnWidth = 760;

    private readonly PluginRef _plugin;
    private readonly IPluginBridge? _bridge;
    private readonly Grid _list = new() { ColumnSpacing = 12, RowSpacing = 2 };
    private readonly TextBlock _status = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly TextBlock _count = TextStyles.Text("", TextStyles.TertiaryCaption);
    private readonly AutoSuggestBox _search = new()
    {
        PlaceholderText = "Search parameters", QueryIcon = new SymbolIcon(Symbol.Find),
        Visibility = Visibility.Collapsed, HorizontalAlignment = HorizontalAlignment.Stretch,
    };
    private readonly RadioButton _allFilter = new() { Content = "All", GroupName = "", IsChecked = true };
    private readonly RadioButton _changedFilter = new() { Content = "Changed", GroupName = "" };
    private readonly Border _filters;
    private readonly ToggleMenuFlyoutItem _showAll = new() { Text = "Show editor-only and MIDI parameters" };
    private readonly MenuFlyoutItem _resetAll = new() { Text = "Reset changed to defaults", Icon = new FontIcon { Glyph = "\uE777" } };
    private readonly MenuFlyoutItem _window = new() { Icon = new FontIcon { Glyph = "\uE8A7" } };
    private readonly Dictionary<uint, Row> _rows = [];
    /// <summary>The rows shown, by group; a single group has no heading.</summary>
    private List<(string Unit, List<Row> Rows)> _groups = [];
    private readonly Dictionary<uint, double> _values = [];
    private readonly Dictionary<uint, double> _pending = [];
    private readonly DispatcherTimer _send = new() { Interval = TimeSpan.FromMilliseconds(40) };
    private IReadOnlyList<PluginParameter> _parameters = [];
    private bool _updating;
    private bool _editorOpen;
    private string? _error;
    private int _columns = 1;

    /// <summary>One parameter's controls; at most one of Slider, Toggle and Choice is set.</summary>
    private sealed class Row
    {
        public required PluginParameter Parameter { get; init; }
        public required Border Root { get; init; }
        public required TextBlock Value { get; init; }
        public required Ellipse Changed { get; init; }
        public Slider? Slider { get; init; }
        public ToggleSwitch? Toggle { get; init; }
        public ComboBox? Choice { get; init; }
    }

    public PluginControlsView(PluginRef plugin, IPluginBridge? bridge, bool editorOpen, string? error)
    {
        _plugin = plugin;
        _bridge = bridge;
        _editorOpen = editorOpen;
        _error = error;
        AutomationProperties.SetAutomationId(this, "PluginControls");
        _send.Tick += async (_, _) => await FlushAsync();
        _search.TextChanged += (_, e) => { if (e.Reason == AutoSuggestionBoxTextChangeReason.UserInput) { Render(); } };
        AutomationProperties.SetName(_search, "Find a parameter");

        // "All | Changed": a small segmented control.
        var group = $"PluginFilter{GetHashCode()}";
        _allFilter.GroupName = _changedFilter.GroupName = group;
        _filters = new Border
        {
            Padding = new(2), CornerRadius = new(8), Background = (Brush)Application.Current.Resources["SegmentTrackBrush"],
            Child = new Grid
            {
                ColumnSpacing = 2,
                ColumnDefinitions = { new() { Width = GridLength.Auto }, new() { Width = GridLength.Auto } },
                Children = { _allFilter, _changedFilter },
            },
        };
        Grid.SetColumn(_changedFilter, 1);
        foreach (var segment in new[] { _allFilter, _changedFilter })
        {
            segment.Style = TextStyles.Get("SegmentStyle");
            segment.Padding = new(10, 3, 10, 4);
            segment.FontSize = 12;
            segment.Checked += (_, _) => Render();
        }
        AutomationProperties.SetName(_filters, "Show parameters");

        var more = new Button
        {
            Content = new FontIcon { Glyph = "\uE712", FontSize = 16 }, Width = 32, Height = 32,
            Style = TextStyles.Get("QuietButtonStyle"), VerticalAlignment = VerticalAlignment.Center,
        };
        AutomationProperties.SetName(more, "Parameter options");
        ToolTipService.SetToolTip(more, "More");
        _showAll.Click += (_, _) => Render();
        _resetAll.Click += (_, _) => ResetChanged();
        _window.Click += async (_, _) => await ToggleWindowAsync();
        more.Flyout = new MenuFlyout { Items = { _showAll, _resetAll, new MenuFlyoutSeparator(), _window } };

        var title = TextStyles.Text("Parameters", TextStyles.BodyStrong);
        var heading = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, VerticalAlignment = VerticalAlignment.Center, Children = { title, _count } };
        _count.VerticalAlignment = VerticalAlignment.Center;
        _count.Margin = new(0, 2, 0, 0);
        var toolbar = new Grid { ColumnSpacing = 8 };
        toolbar.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        toolbar.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        toolbar.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        toolbar.Children.Add(heading);
        toolbar.Children.Add(_filters); Grid.SetColumn(_filters, 1);
        toolbar.Children.Add(more); Grid.SetColumn(more, 2);

        var root = new StackPanel { Spacing = 10 };
        root.Children.Add(toolbar);
        root.Children.Add(_search);
        root.Children.Add(_status);
        root.Children.Add(_list);
        Content = root;
        SizeChanged += (_, e) =>
        {
            var columns = e.NewSize.Width >= TwoColumnWidth ? 2 : 1;
            if (columns != _columns) { _columns = columns; Arrange(); }
        };
        UpdateWindowItem();
        Loaded += async (_, _) => await ReloadAsync();
        Unloaded += (_, _) => _send.Stop();
    }

    public string Id => _plugin.Id;

    public void SetEditorOpen(bool open) { _editorOpen = open; UpdateWindowItem(); }

    public async void SetError(string? error)
    {
        if (_error == error) { return; }
        var wasBroken = _error is not null;
        _error = error;
        UpdateWindowItem();
        if (wasBroken && error is null) { await ReloadAsync(); }
        else if (error is not null) { ShowStatus(error); }
    }

    /// <summary>Applies values the plugin's own window changed.</summary>
    public void Apply(PluginParametersChanged change)
    {
        if (change.Reset) { _ = ReloadAsync(); return; }
        foreach (var value in change.Values ?? [])
        {
            if (_pending.ContainsKey(value.ParamId)) { continue; } // our own edit wins
            _values[value.ParamId] = value.Value;
            if (_rows.TryGetValue(value.ParamId, out var row)) { Show(row, value.Value, value.Text); }
        }
        UpdateCount();
    }

    private void UpdateWindowItem()
    {
        _window.Text = _editorOpen ? "Close plugin window" : "Open plugin window";
        _window.IsEnabled = _bridge is not null && _error is null;
    }

    private void ShowStatus(string text)
    {
        _status.Text = text;
        _status.Visibility = text.Length == 0 ? Visibility.Collapsed : Visibility.Visible;
    }

    private async Task ToggleWindowAsync()
    {
        if (_bridge is null) { return; }
        try
        {
            if (_editorOpen) { await _bridge.CloseEditorAsync(_plugin.Id); _editorOpen = false; }
            else { await _bridge.OpenEditorAsync(_plugin.Id); _editorOpen = true; }
            UpdateWindowItem();
        }
        catch (EngineException error) { ShowStatus(error.Message); }
        catch (IOException error) { ShowStatus(error.Message); }
    }

    private async Task ReloadAsync()
    {
        if (_bridge is null) { ShowStatus("Connect to the audio engine to edit this plugin."); return; }
        if (_error is not null) { ShowStatus(_error); _list.Children.Clear(); _rows.Clear(); return; }
        ShowStatus("Loading parameters…");
        try
        {
            _parameters = await _bridge.ParametersAsync(_plugin.Id);
            _values.Clear();
            foreach (var parameter in _parameters) { _values[parameter.Id] = parameter.Value; }
            Render();
        }
        catch (EngineException error) { ShowStatus(error.Message); }
        catch (IOException error) { ShowStatus(error.Message); }
    }

    private double ValueOf(PluginParameter parameter) => _values.TryGetValue(parameter.Id, out var value) ? value : parameter.Value;

    private static bool IsChanged(PluginParameter parameter, double value) =>
        !parameter.ReadOnly && Math.Abs(value - parameter.DefaultValue) > (parameter.StepCount > 0 ? 0.5 / parameter.StepCount : 1e-4);

    /// <summary>The parameters worth showing: automatable sound parameters unless the menu asks for all.</summary>
    private List<PluginParameter> Visible()
    {
        var usable = _parameters.Where(p => !p.Hidden && !p.Bypass).ToList();
        var sound = usable.Where(p => p.CanAutomate && !p.Title.StartsWith("MIDI", StringComparison.OrdinalIgnoreCase)).ToList();
        _showAll.IsEnabled = usable.Count > sound.Count && sound.Count > 0;
        return _showAll.IsChecked || sound.Count == 0 ? usable : sound;
    }

    private void Render()
    {
        _list.Children.Clear(); _rows.Clear();
        var visible = Visible();
        _search.Visibility = visible.Count > 8 ? Visibility.Visible : Visibility.Collapsed;
        _search.PlaceholderText = $"Search {visible.Count} parameters";
        var query = _search.Text.Trim();
        var changedOnly = _changedFilter.IsChecked == true;
        var matching = visible
            .Where(p => PluginParameterKinds.Matches(p, query))
            .Where(p => !changedOnly || IsChanged(p, ValueOf(p)))
            .ToList();
        _groups = [];
        foreach (var (unit, parameters) in PluginParameterKinds.Groups(matching.Take(MaxShown)))
        {
            var rows = parameters.Select(p => _rows[p.Id] = BuildRow(p)).ToList();
            _groups.Add((unit, rows));
        }
        Arrange();
        ShowStatus(visible.Count == 0
            ? "This plugin has no adjustable parameters here; use its own window."
            : matching.Count == 0
                ? changedOnly && query.Length == 0 ? "Every parameter is at its default." : $"No parameter matches “{query}”."
                : matching.Count > MaxShown
                    ? $"Showing {MaxShown} of {matching.Count}. Search to find the others."
                    : string.Empty);
        UpdateCount();
    }

    /// <summary>
    /// Lays the rows out in one or two columns, filled down each column in order.
    /// With several groups, each starts with its name across the columns.
    /// </summary>
    private void Arrange()
    {
        _list.Children.Clear();
        _list.ColumnDefinitions.Clear(); _list.RowDefinitions.Clear();
        for (var c = 0; c < _columns; c++) { _list.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) }); }
        var top = 0;
        foreach (var (unit, rows) in _groups)
        {
            if (_groups.Count > 1)
            {
                var heading = TextStyles.Text(unit, TextStyles.BodyStrong);
                heading.Margin = new(8, top == 0 ? 0 : 12, 0, 2);
                AutomationProperties.SetHeadingLevel(heading, Microsoft.UI.Xaml.Automation.Peers.AutomationHeadingLevel.Level3);
                _list.RowDefinitions.Add(new() { Height = GridLength.Auto });
                Grid.SetRow(heading, top); Grid.SetColumnSpan(heading, _columns);
                _list.Children.Add(heading);
                top++;
            }
            var perColumn = (rows.Count + _columns - 1) / Math.Max(1, _columns);
            for (var r = 0; r < perColumn; r++) { _list.RowDefinitions.Add(new() { Height = GridLength.Auto }); }
            for (var i = 0; i < rows.Count; i++)
            {
                var element = rows[i].Root;
                Grid.SetColumn(element, perColumn == 0 ? 0 : i / perColumn);
                Grid.SetRow(element, top + (perColumn == 0 ? 0 : i % perColumn));
                Grid.SetColumnSpan(element, 1);
                _list.Children.Add(element);
            }
            top += perColumn;
        }
    }

    private void UpdateCount()
    {
        var visible = Visible();
        var changed = visible.Count(p => IsChanged(p, ValueOf(p)));
        _count.Text = visible.Count == 0 ? string.Empty : changed > 0 ? $"{visible.Count} · {changed} changed" : $"{visible.Count}";
        _resetAll.IsEnabled = changed > 0;
        _filters.Visibility = visible.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    private Row BuildRow(PluginParameter parameter)
    {
        var value = ValueOf(parameter);
        var title = string.IsNullOrEmpty(parameter.Units) ? parameter.Title : $"{parameter.Title} ({parameter.Units})";
        var kind = PluginParameterKinds.Kind(parameter);
        var grid = new Grid { ColumnSpacing = 10, MinHeight = 32 };
        grid.ColumnDefinitions.Add(new() { Width = new(6) });
        grid.ColumnDefinitions.Add(new() { Width = new(0.8, GridUnitType.Star), MinWidth = 90 });
        grid.ColumnDefinitions.Add(new() { Width = new(1.2, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new() { Width = new(84) });

        // Not at its default: a small accent dot before the name.
        var dot = new Ellipse
        {
            Width = 6, Height = 6, VerticalAlignment = VerticalAlignment.Center,
            Fill = (Brush)Application.Current.Resources["AccentFillColorDefaultBrush"], Opacity = 0,
        };
        ToolTipService.SetToolTip(dot, "Changed from its default");
        grid.Children.Add(dot);

        var name = TextStyles.Text(title, TextStyles.Body);
        name.VerticalAlignment = VerticalAlignment.Center;
        ToolTipService.SetToolTip(name, $"{title}\nDouble-click to reset to its default");
        grid.Children.Add(name); Grid.SetColumn(name, 1);

        // The value in body text, not a faint caption, so it reads at a glance.
        var text = TextStyles.Text(parameter.Text, TextStyles.Body);
        text.VerticalAlignment = VerticalAlignment.Center;
        text.TextAlignment = TextAlignment.Right;
        text.HorizontalAlignment = HorizontalAlignment.Stretch;

        Slider? slider = null;
        ToggleSwitch? toggle = null;
        ComboBox? choice = null;
        if (kind == ParameterControlKind.Text)
        {
            grid.Children.Add(text); Grid.SetColumn(text, 2); Grid.SetColumnSpan(text, 2);
            text.TextAlignment = TextAlignment.Left;
        }
        else if (kind == ParameterControlKind.Toggle)
        {
            // On/off: a switch, with the plugin's own word for the state beside it.
            toggle = new ToggleSwitch
            {
                IsOn = value >= 0.5, OnContent = null, OffContent = null, MinWidth = 0, Margin = new(0, 0, -12, 0),
                VerticalAlignment = VerticalAlignment.Center, HorizontalAlignment = HorizontalAlignment.Right,
            };
            AutomationProperties.SetName(toggle, $"{parameter.Title} parameter");
            toggle.Toggled += (_, _) => { if (!_updating) { Edit(parameter, toggle.IsOn ? 1 : 0); } };
            grid.Children.Add(toggle); Grid.SetColumn(toggle, 2);
            grid.Children.Add(text); Grid.SetColumn(text, 3);
        }
        else if (kind == ParameterControlKind.Choice)
        {
            // Named choices: a dropdown with every one, as the plugin names them.
            choice = new ComboBox
            {
                ItemsSource = parameter.Steps, HorizontalAlignment = HorizontalAlignment.Stretch, VerticalAlignment = VerticalAlignment.Center,
                MinWidth = 0, MinHeight = 30, Padding = new(10, 3, 6, 4), FontSize = 13,
                SelectedIndex = PluginParameterKinds.StepIndex(value, parameter.StepCount),
            };
            AutomationProperties.SetName(choice, $"{parameter.Title} parameter");
            var steps = parameter.StepCount;
            choice.SelectionChanged += (_, _) =>
            {
                if (!_updating && choice.SelectedIndex >= 0) { Edit(parameter, PluginParameterKinds.StepValue(choice.SelectedIndex, steps)); }
            };
            grid.Children.Add(choice); Grid.SetColumn(choice, 2); Grid.SetColumnSpan(choice, 2);
        }
        else if (kind == ParameterControlKind.Stepper)
        {
            // A short list the plugin did not name for us: step through it, showing its text.
            var steps = parameter.StepCount;
            Button Step(string glyph, int direction, string label)
            {
                var button = new Button
                {
                    Content = new FontIcon { Glyph = glyph, FontSize = 10 }, Width = 28, Height = 28,
                    Style = TextStyles.Get("QuietButtonStyle"), VerticalAlignment = VerticalAlignment.Center,
                };
                AutomationProperties.SetName(button, $"{label} {parameter.Title}");
                button.Click += (_, _) => StepBy(parameter, direction);
                return button;
            }
            text.TextAlignment = TextAlignment.Center;
            var pill = new Grid
            {
                Height = 30, CornerRadius = new(8), VerticalAlignment = VerticalAlignment.Center,
                Background = (Brush)Application.Current.Resources["SegmentTrackBrush"],
                ColumnDefinitions = { new() { Width = GridLength.Auto }, new() { Width = new(1, GridUnitType.Star) }, new() { Width = GridLength.Auto } },
            };
            var previous = Step("\uE76B", -1, "Previous");
            var next = Step("\uE76C", 1, "Next");
            pill.Children.Add(previous);
            pill.Children.Add(text); Grid.SetColumn(text, 1);
            pill.Children.Add(next); Grid.SetColumn(next, 2);
            AutomationProperties.SetName(pill, $"{parameter.Title} parameter, {steps + 1} choices");
            pill.PointerWheelChanged += (_, e) =>
            {
                StepBy(parameter, e.GetCurrentPoint(pill).Properties.MouseWheelDelta > 0 ? 1 : -1);
                e.Handled = true;
            };
            grid.Children.Add(pill); Grid.SetColumn(pill, 2); Grid.SetColumnSpan(pill, 2);
        }
        else
        {
            slider = new Slider
            {
                Minimum = 0, Maximum = 1, Value = value,
                StepFrequency = parameter.StepCount > 0 ? 1.0 / parameter.StepCount : 0.001,
                SmallChange = parameter.StepCount > 0 ? 1.0 / parameter.StepCount : 0.01,
                LargeChange = parameter.StepCount > 0 ? Math.Max(1.0 / parameter.StepCount, 0.1) : 0.1,
                IsThumbToolTipEnabled = false, VerticalAlignment = VerticalAlignment.Center,
            };
            AutomationProperties.SetName(slider, $"{parameter.Title} parameter");
            slider.ValueChanged += (_, e) => { if (!_updating && Math.Abs(e.NewValue - e.OldValue) >= 1e-9) { Edit(parameter, e.NewValue); } };
            grid.Children.Add(slider); Grid.SetColumn(slider, 2);
            grid.Children.Add(text); Grid.SetColumn(text, 3);
        }

        var root = new Border { Child = grid, Padding = new(2, 1, 10, 1), CornerRadius = new(6), Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent) };
        var hover = (Brush)Application.Current.Resources["SegmentTrackBrush"];
        var idle = root.Background;
        root.PointerEntered += (_, _) => root.Background = hover;
        root.PointerExited += (_, _) => root.Background = idle;
        if (!parameter.ReadOnly)
        {
            root.DoubleTapped += (_, e) =>
            {
                // Double-clicking a stepper's arrows steps twice, and a dropdown opens; neither is a reset.
                if (FromButton(e.OriginalSource as DependencyObject, root)) { return; }
                Reset(parameter); e.Handled = true;
            };
            var reset = new MenuFlyoutItem { Text = "Reset to default", Icon = new FontIcon { Glyph = "\uE777" } };
            reset.Click += (_, _) => Reset(parameter);
            root.ContextFlyout = new MenuFlyout { Items = { reset } };
        }
        var row = new Row { Parameter = parameter, Root = root, Value = text, Changed = dot, Slider = slider, Toggle = toggle, Choice = choice };
        Show(row, value, parameter.Text);
        return row;
    }

    private static bool FromButton(DependencyObject? element, DependencyObject stop)
    {
        for (; element is not null && element != stop; element = VisualTreeHelper.GetParent(element))
        {
            if (element is ButtonBase or ComboBox) { return true; }
        }
        return false;
    }

    /// <summary>Shows a value in a row's control, its text and its changed dot.</summary>
    private void Show(Row row, double value, string? text)
    {
        _updating = true;
        try
        {
            if (row.Slider is { } slider && Math.Abs(slider.Value - value) > 1e-9) { slider.Value = value; }
            if (row.Toggle is { } toggle && toggle.IsOn != value >= 0.5) { toggle.IsOn = value >= 0.5; }
            if (row.Choice is { } choice)
            {
                var index = PluginParameterKinds.StepIndex(value, row.Parameter.StepCount);
                if (choice.SelectedIndex != index) { choice.SelectedIndex = index; }
            }
            if (text is not null && row.Value.Text != text) { row.Value.Text = text; }
            row.Changed.Opacity = IsChanged(row.Parameter, value) ? 1 : 0;
        }
        finally { _updating = false; }
    }

    private void StepBy(PluginParameter parameter, int direction)
    {
        var steps = parameter.StepCount;
        var index = PluginParameterKinds.StepIndex(ValueOf(parameter), steps) + direction;
        Edit(parameter, PluginParameterKinds.StepValue(index, steps));
    }

    private void Reset(PluginParameter parameter) => Edit(parameter, parameter.DefaultValue);

    private void ResetChanged()
    {
        foreach (var parameter in Visible().Where(p => IsChanged(p, ValueOf(p)))) { Edit(parameter, parameter.DefaultValue); }
    }

    /// <summary>Records an edit and shows it; edits go to the engine in batches (see <see cref="FlushAsync"/>).</summary>
    private void Edit(PluginParameter parameter, double value)
    {
        value = Math.Clamp(value, 0, 1);
        _values[parameter.Id] = value;
        _pending[parameter.Id] = value;
        if (_rows.TryGetValue(parameter.Id, out var row)) { Show(row, value, null); }
        UpdateCount();
        if (!_send.IsEnabled) { _send.Start(); }
    }

    private async Task FlushAsync()
    {
        _send.Stop();
        if (_bridge is null) { _pending.Clear(); return; }
        foreach (var (id, value) in _pending.ToArray())
        {
            try
            {
                var text = await _bridge.SetParameterAsync(_plugin.Id, id, value);
                if (_rows.TryGetValue(id, out var row) && _values.TryGetValue(id, out var current)) { Show(row, current, text); }
            }
            catch (EngineException error) { ShowStatus(error.Message); }
            catch (IOException) { }
            if (_pending.TryGetValue(id, out var latest) && latest == value) { _pending.Remove(id); }
        }
        if (_pending.Count > 0) { _send.Start(); }
    }
}
