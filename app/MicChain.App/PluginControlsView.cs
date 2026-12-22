using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Documents;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;
using Windows.System;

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
/// a dropdown listing every named choice (key, scale, mode), and a slider with
/// click-to-type precision entry for anything continuous. Parameters are grouped
/// under the plugin's units (or repeated module prefixes when a plugin reports
/// no units), filterable by group, search, or changed state. Values follow edits
/// made in the plugin's own window, and edits here show up there.
/// </summary>
public sealed class PluginControlsView : UserControl
{
    /// <summary>Parameters shown at once; group filters and search find the rest.</summary>
    private const int MaxShown = 96;
    /// <summary>Two columns of rows from this width.</summary>
    private const double TwoColumnWidth = 780;
    /// <summary>Stack label/value above control below this width so controls never clip.</summary>
    private const double StackedWidth = 380;

    private readonly PluginRef _plugin;
    private readonly IPluginBridge? _bridge;
    private readonly StackPanel _list = new() { Spacing = 10 };
    private readonly FlowPanel _groupBar = new() { Spacing = 4, LineSpacing = 4, Visibility = Visibility.Collapsed };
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
    private readonly Dictionary<uint, PluginParameter> _byId = [];
    private readonly Dictionary<uint, Row> _rows = [];
    /// <summary>The rows shown, by group.</summary>
    private List<(string Unit, List<Row> Rows)> _groups = [];
    private readonly Dictionary<uint, double> _values = [];
    private readonly Dictionary<uint, string> _texts = [];
    private readonly Dictionary<uint, double> _pending = [];
    private readonly DispatcherTimer _send = new() { Interval = TimeSpan.FromMilliseconds(40) };
    private IReadOnlyList<PluginParameter> _parameters = [];
    private List<string> _groupBarNames = [];
    private string? _selectedGroup;
    private bool _updating;
    private bool _updatingGroups;
    private bool _editorOpen;
    private string? _error;
    private int _columns = 1;
    private bool _stacked;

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
        public Button? ValueButton { get; init; }
        public TextBox? Editor { get; init; }
        public MenuFlyoutItem? ResetItem { get; init; }
        public bool Editing { get; set; }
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

        // "All | Changed": shared segmented control styles.
        var group = $"PluginFilter{GetHashCode()}";
        _allFilter.GroupName = _changedFilter.GroupName = group;
        var filterGrid = new Grid { ColumnSpacing = 2 };
        filterGrid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        filterGrid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        filterGrid.Children.Add(_allFilter);
        filterGrid.Children.Add(_changedFilter);
        Grid.SetColumn(_changedFilter, 1);
        _filters = new Border
        {
            Style = TextStyles.Get("SegmentTrackStyle"),
            VerticalAlignment = VerticalAlignment.Center,
            Child = filterGrid,
        };
        foreach (var segment in new[] { _allFilter, _changedFilter })
        {
            segment.Style = TextStyles.Get("CompactSegmentStyle");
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
        _count.Margin = new(0, 1, 0, 0);
        var toolbar = new Grid { ColumnSpacing = 8 };
        toolbar.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        toolbar.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        toolbar.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        toolbar.Children.Add(heading);
        toolbar.Children.Add(_filters); Grid.SetColumn(_filters, 1);
        toolbar.Children.Add(more); Grid.SetColumn(more, 2);

        AutomationProperties.SetName(_groupBar, "Parameter groups");

        var root = new StackPanel { Spacing = 10 };
        root.Children.Add(toolbar);
        root.Children.Add(_search);
        root.Children.Add(_groupBar);
        root.Children.Add(_status);
        root.Children.Add(_list);
        Content = root;
        SizeChanged += (_, e) =>
        {
            var width = e.NewSize.Width;
            var columns = width >= TwoColumnWidth ? 2 : 1;
            var stacked = width > 0 && width < StackedWidth;
            if (stacked != _stacked)
            {
                _stacked = stacked;
                _columns = columns;
                Render();
            }
            else if (columns != _columns)
            {
                _columns = columns;
                Arrange();
            }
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
            var display = _byId.TryGetValue(value.ParamId, out var param)
                ? PluginParameterKinds.Display(param, value.Value, value.Text)
                : value.Text;
            if (!string.IsNullOrWhiteSpace(display)) { _texts[value.ParamId] = display; }
            if (_rows.TryGetValue(value.ParamId, out var row)) { Show(row, value.Value, display); }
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
        if (_error is not null) { ShowStatus(_error); _list.Children.Clear(); _rows.Clear(); _groupBar.Visibility = Visibility.Collapsed; return; }
        ShowStatus("Loading parameters…");
        try
        {
            _parameters = await _bridge.ParametersAsync(_plugin.Id);
            _byId.Clear();
            _values.Clear();
            _texts.Clear();
            foreach (var parameter in _parameters)
            {
                _byId[parameter.Id] = parameter;
                _values[parameter.Id] = parameter.Value;
                _texts[parameter.Id] = PluginParameterKinds.Display(parameter, parameter.Value, parameter.Text);
            }
            Render();
        }
        catch (EngineException error) { ShowStatus(error.Message); }
        catch (IOException error) { ShowStatus(error.Message); }
    }

    private double ValueOf(PluginParameter parameter) => _values.TryGetValue(parameter.Id, out var value) ? value : parameter.Value;

    private string TextOf(PluginParameter parameter) =>
        _texts.TryGetValue(parameter.Id, out var text)
            ? text
            : PluginParameterKinds.Display(parameter, ValueOf(parameter), parameter.Text);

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

    private void SyncGroupBar(IReadOnlyList<(string Unit, IReadOnlyList<PluginParameter> Parameters)> allGroups)
    {
        if (allGroups.Count <= 1)
        {
            _selectedGroup = null;
            _groupBarNames = [];
            _groupBar.Children.Clear();
            _groupBar.Visibility = Visibility.Collapsed;
            return;
        }

        var names = allGroups.Select(g => g.Unit).ToList();
        if (_selectedGroup is not null && !names.Contains(_selectedGroup, StringComparer.OrdinalIgnoreCase))
        {
            _selectedGroup = null;
        }
        if (names.SequenceEqual(_groupBarNames))
        {
            _groupBar.Visibility = Visibility.Visible;
            return;
        }

        _groupBarNames = names;
        _updatingGroups = true;
        try
        {
            _groupBar.Children.Clear();
            var radioGroup = $"PluginParamGroups{GetHashCode()}";
            RadioButton Pill(string label, string? target, string tip)
            {
                var button = new RadioButton
                {
                    Content = label,
                    GroupName = radioGroup,
                    Style = TextStyles.Get("CompactSegmentStyle"),
                    Padding = new(9, 4, 9, 4),
                    IsChecked = string.Equals(_selectedGroup, target, StringComparison.OrdinalIgnoreCase),
                };
                AutomationProperties.SetName(button, target is null ? "All parameter groups" : $"{label} group");
                ToolTipService.SetToolTip(button, tip);
                button.Checked += (_, _) =>
                {
                    if (_updatingGroups || string.Equals(_selectedGroup, target, StringComparison.OrdinalIgnoreCase)) { return; }
                    _selectedGroup = target;
                    Render();
                };
                return button;
            }

            _groupBar.Children.Add(Pill("All", null, $"All {allGroups.Sum(g => g.Parameters.Count)} parameters"));
            foreach (var (unit, parameters) in allGroups)
            {
                var noun = parameters.Count == 1 ? "parameter" : "parameters";
                _groupBar.Children.Add(Pill(unit, unit, $"{unit} ({parameters.Count} {noun})"));
            }
            _groupBar.Visibility = Visibility.Visible;
        }
        finally { _updatingGroups = false; }
    }

    private void Render()
    {
        _list.Children.Clear();
        _rows.Clear();
        var visible = Visible();
        var allGroups = PluginParameterKinds.Groups(visible);
        var hasMultipleGroups = allGroups.Count > 1;
        SyncGroupBar(allGroups);

        _search.Visibility = visible.Count > 8 ? Visibility.Visible : Visibility.Collapsed;
        _search.PlaceholderText = $"Search {visible.Count} parameters";
        var query = _search.Text.Trim();
        var changedOnly = _changedFilter.IsChecked == true;

        var filteredGroups = new List<(string Unit, List<PluginParameter> Parameters)>();
        var totalMatching = 0;
        var shownCount = 0;
        foreach (var (unit, parameters) in allGroups)
        {
            if (_selectedGroup is not null && !string.Equals(unit, _selectedGroup, StringComparison.OrdinalIgnoreCase)) { continue; }
            var matches = parameters
                .Where(p => PluginParameterKinds.Matches(p, query))
                .Where(p => !changedOnly || IsChanged(p, ValueOf(p)))
                .ToList();
            if (matches.Count == 0) { continue; }
            totalMatching += matches.Count;
            if (shownCount >= MaxShown) { continue; }
            var slice = matches.Take(MaxShown - shownCount).ToList();
            shownCount += slice.Count;
            filteredGroups.Add((unit, slice));
        }

        _groups = [];
        foreach (var (unit, parameters) in filteredGroups)
        {
            var shorten = hasMultipleGroups && !string.Equals(unit, PluginParameterKinds.General, StringComparison.OrdinalIgnoreCase);
            var rows = parameters.Select(p => _rows[p.Id] = BuildRow(p, unit, shorten)).ToList();
            _groups.Add((unit, rows));
        }

        Arrange(showGroupHeaders: hasMultipleGroups);
        ShowStatus(visible.Count == 0
            ? "This plugin has no adjustable parameters here; use its own window."
            : totalMatching == 0
                ? changedOnly && query.Length == 0
                    ? _selectedGroup is null ? "Every parameter is at its default." : $"Every parameter in {_selectedGroup} is at its default."
                    : $"No parameter matches “{query}”."
                : totalMatching > MaxShown
                    ? $"Showing {MaxShown} of {totalMatching}. Choose a group or search to find the others."
                    : string.Empty);
        UpdateCount();
    }

    private bool _showGroupHeaders;

    /// <summary>
    /// Lays each group into a translucent card with one or two columns of aligned rows.
    /// </summary>
    private void Arrange(bool? showGroupHeaders = null)
    {
        if (showGroupHeaders is { } flag) { _showGroupHeaders = flag; }
        _list.Children.Clear();
        var columns = _stacked ? 1 : _columns;
        foreach (var (unit, rows) in _groups)
        {
            var grid = new Grid { ColumnSpacing = 24, RowSpacing = 2 };
            for (var c = 0; c < columns; c++) { grid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) }); }
            var perColumn = (rows.Count + columns - 1) / Math.Max(1, columns);
            for (var r = 0; r < perColumn; r++) { grid.RowDefinitions.Add(new() { Height = GridLength.Auto }); }
            for (var i = 0; i < rows.Count; i++)
            {
                var element = rows[i].Root;
                if (element.Parent is Panel oldParent) { oldParent.Children.Remove(element); }
                Grid.SetColumn(element, perColumn == 0 ? 0 : i / perColumn);
                Grid.SetRow(element, perColumn == 0 ? 0 : i % perColumn);
                Grid.SetColumnSpan(element, 1);
                grid.Children.Add(element);
            }

            var cardBody = new StackPanel { Spacing = 6 };
            if (_showGroupHeaders)
            {
                var header = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, Margin = new(8, 0, 8, 2) };
                var title = TextStyles.Text(unit, "SettingsSectionStyle");
                title.Margin = new(0);
                AutomationProperties.SetHeadingLevel(title, Microsoft.UI.Xaml.Automation.Peers.AutomationHeadingLevel.Level3);
                var count = TextStyles.Text(rows.Count.ToString(System.Globalization.CultureInfo.CurrentCulture), TextStyles.TertiaryCaption);
                count.VerticalAlignment = VerticalAlignment.Center;
                header.Children.Add(title);
                header.Children.Add(count);
                cardBody.Children.Add(header);
            }
            cardBody.Children.Add(grid);

            var card = TextStyles.Card(cardBody);
            card.CornerRadius = new(12);
            card.Padding = new(10, 10, 10, 10);
            _list.Children.Add(card);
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

    private Row BuildRow(PluginParameter parameter, string group, bool shortenTitle)
    {
        var value = ValueOf(parameter);
        var currentText = TextOf(parameter);
        var labelText = shortenTitle ? PluginParameterKinds.ShortTitle(parameter, group) : parameter.Title;
        if (!string.IsNullOrEmpty(parameter.Units) && !labelText.Contains(parameter.Units, StringComparison.OrdinalIgnoreCase))
        {
            labelText = $"{labelText} ({parameter.Units})";
        }
        var fullTitle = string.IsNullOrEmpty(parameter.Units) ? parameter.Title : $"{parameter.Title} ({parameter.Units})";
        var kind = PluginParameterKinds.Kind(parameter);

        var grid = new Grid { ColumnSpacing = 10, RowSpacing = _stacked ? 4 : 0, MinHeight = 34 };
        if (_stacked)
        {
            grid.ColumnDefinitions.Add(new() { Width = new(8) });
            grid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
            grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        }
        else
        {
            grid.ColumnDefinitions.Add(new() { Width = new(8) });
            grid.ColumnDefinitions.Add(new() { Width = new(0.85, GridUnitType.Star), MinWidth = 96 });
            grid.ColumnDefinitions.Add(new() { Width = new(1.15, GridUnitType.Star), MinWidth = 110 });
            grid.ColumnDefinitions.Add(new() { Width = new(88) });
        }

        // Not at its default: a small lime accent dot before the name.
        var dot = new Ellipse
        {
            Width = 6, Height = 6, VerticalAlignment = VerticalAlignment.Center, HorizontalAlignment = HorizontalAlignment.Center,
            Fill = (Brush)Application.Current.Resources["AccentFillColorDefaultBrush"], Opacity = 0,
        };
        ToolTipService.SetToolTip(dot, "Changed from default");
        grid.Children.Add(dot);

        var name = TextStyles.Text(labelText, TextStyles.Body);
        name.VerticalAlignment = VerticalAlignment.Center;
        ToolTipService.SetToolTip(name, parameter.ReadOnly
            ? fullTitle
            : $"{fullTitle}\nDouble-click to reset to default");
        grid.Children.Add(name); Grid.SetColumn(name, 1);

        // Clear current value in system UI font with tabular numerals.
        var text = TextStyles.Text(currentText, TextStyles.BodyStrong);
        text.FontSize = 12.5;
        text.VerticalAlignment = VerticalAlignment.Center;
        text.TextAlignment = TextAlignment.Right;
        text.HorizontalAlignment = HorizontalAlignment.Stretch;
        Typography.SetNumeralAlignment(text, FontNumeralAlignment.Tabular);

        Slider? slider = null;
        ToggleSwitch? toggle = null;
        ComboBox? choice = null;
        Button? valueButton = null;
        TextBox? editor = null;
        Row? row = null;

        if (kind == ParameterControlKind.Text)
        {
            text.Style = TextStyles.Get(TextStyles.SecondaryBody);
            text.FontSize = 12.5;
            grid.Children.Add(text);
            if (_stacked) { Grid.SetColumn(text, 2); }
            else { Grid.SetColumn(text, 2); Grid.SetColumnSpan(text, 2); }
        }
        else if (kind == ParameterControlKind.Toggle)
        {
            // On/off: shared RowToggleStyle keeps switches flush and evenly aligned.
            toggle = new ToggleSwitch
            {
                IsOn = value >= 0.5,
                Style = TextStyles.Get("RowToggleStyle"),
            };
            AutomationProperties.SetName(toggle, $"{parameter.Title} parameter");
            toggle.Toggled += (_, _) => { if (!_updating) { Edit(parameter, toggle.IsOn ? 1 : 0); } };
            if (_stacked)
            {
                var rightSlot = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, VerticalAlignment = VerticalAlignment.Center };
                rightSlot.Children.Add(text);
                rightSlot.Children.Add(toggle);
                grid.Children.Add(rightSlot); Grid.SetColumn(rightSlot, 2);
            }
            else
            {
                grid.Children.Add(toggle); Grid.SetColumn(toggle, 2);
                grid.Children.Add(text); Grid.SetColumn(text, 3);
            }
        }
        else if (kind == ParameterControlKind.Choice)
        {
            choice = new ComboBox
            {
                ItemsSource = parameter.Steps, HorizontalAlignment = HorizontalAlignment.Stretch, VerticalAlignment = VerticalAlignment.Center,
                MinWidth = 0, MinHeight = 30, Padding = new(10, 4, 8, 4), FontSize = 13, CornerRadius = new(8),
                SelectedIndex = PluginParameterKinds.StepIndex(value, parameter.StepCount),
            };
            AutomationProperties.SetName(choice, $"{parameter.Title} parameter");
            var steps = parameter.StepCount;
            choice.SelectionChanged += (_, _) =>
            {
                if (!_updating && choice.SelectedIndex >= 0) { Edit(parameter, PluginParameterKinds.StepValue(choice.SelectedIndex, steps)); }
            };
            grid.Children.Add(choice);
            if (_stacked) { Grid.SetRow(choice, 1); Grid.SetColumn(choice, 1); Grid.SetColumnSpan(choice, 2); }
            else { Grid.SetColumn(choice, 2); Grid.SetColumnSpan(choice, 2); }
        }
        else if (kind == ParameterControlKind.Stepper)
        {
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
            grid.Children.Add(pill);
            if (_stacked) { Grid.SetRow(pill, 1); Grid.SetColumn(pill, 1); Grid.SetColumnSpan(pill, 2); }
            else { Grid.SetColumn(pill, 2); Grid.SetColumnSpan(pill, 2); }
        }
        else
        {
            var discrete = parameter.StepCount > 0;
            var step = discrete ? 1.0 / parameter.StepCount : 0.0005;
            slider = new Slider
            {
                Minimum = 0, Maximum = 1, Value = value,
                StepFrequency = step,
                SmallChange = discrete ? step : 0.005,
                LargeChange = discrete ? Math.Max(step, 0.05) : 0.05,
                IsThumbToolTipEnabled = false, VerticalAlignment = VerticalAlignment.Center,
            };
            AutomationProperties.SetName(slider, $"{parameter.Title} parameter");
            slider.ValueChanged += (_, e) => { if (!_updating && Math.Abs(e.NewValue - e.OldValue) >= 1e-9) { Edit(parameter, e.NewValue); } };
            slider.PointerWheelChanged += (_, e) =>
            {
                var mods = e.KeyModifiers;
                var hasMod = mods.HasFlag(VirtualKeyModifiers.Shift) || mods.HasFlag(VirtualKeyModifiers.Control);
                if (slider.FocusState == FocusState.Unfocused && !hasMod) { return; }
                var delta = e.GetCurrentPoint(slider).Properties.MouseWheelDelta;
                if (delta == 0) { return; }
                var increment = discrete
                    ? 1.0 / parameter.StepCount
                    : mods.HasFlag(VirtualKeyModifiers.Shift) ? 0.001 : 0.01;
                Edit(parameter, ValueOf(parameter) + Math.Sign(delta) * increment);
                e.Handled = true;
            };

            // Click-to-type precision percentage entry beside the slider.
            valueButton = new Button
            {
                Content = text,
                Style = TextStyles.Get("QuietButtonStyle"),
                Padding = new(8, 3, 8, 3),
                MinWidth = 0,
                MinHeight = 26,
                CornerRadius = new(8),
                VerticalAlignment = VerticalAlignment.Center,
                HorizontalAlignment = HorizontalAlignment.Right,
            };
            AutomationProperties.SetName(valueButton, $"Edit {parameter.Title} value");
            ToolTipService.SetToolTip(valueButton, "Click to type a percentage (0 to 100%)");

            editor = new TextBox
            {
                Width = 84,
                MinWidth = 72,
                Height = 28,
                MinHeight = 28,
                Padding = new(6, 2, 6, 2),
                FontSize = 12,
                CornerRadius = new(8),
                TextAlignment = TextAlignment.Right,
                VerticalAlignment = VerticalAlignment.Center,
                HorizontalAlignment = HorizontalAlignment.Right,
                Visibility = Visibility.Collapsed,
            };
            AutomationProperties.SetName(editor, $"{parameter.Title} percentage");
            Typography.SetNumeralAlignment(editor, FontNumeralAlignment.Tabular);

            valueButton.Click += (_, _) => { if (row is not null) { BeginInlineEdit(row); } };
            editor.KeyDown += (_, e) =>
            {
                if (row is null) { return; }
                if (e.Key == VirtualKey.Enter) { CommitInlineEdit(row); e.Handled = true; }
                else if (e.Key == VirtualKey.Escape) { CancelInlineEdit(row); e.Handled = true; }
            };
            editor.LostFocus += (_, _) => { if (row is not null) { CommitInlineEdit(row); } };

            var valueSlot = new Grid { HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = VerticalAlignment.Center };
            valueSlot.Children.Add(valueButton);
            valueSlot.Children.Add(editor);

            grid.Children.Add(slider);
            grid.Children.Add(valueSlot);
            if (_stacked)
            {
                Grid.SetColumn(valueSlot, 2);
                Grid.SetRow(slider, 1); Grid.SetColumn(slider, 1); Grid.SetColumnSpan(slider, 2);
            }
            else
            {
                Grid.SetColumn(slider, 2);
                Grid.SetColumn(valueSlot, 3);
            }
        }

        var root = new Border { Child = grid, Padding = new(4, 2, 6, 2), CornerRadius = new(8), Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent) };
        var hover = (Brush)Application.Current.Resources["SegmentTrackBrush"];
        var idle = root.Background;
        root.PointerEntered += (_, _) => root.Background = hover;
        root.PointerExited += (_, _) => root.Background = idle;

        MenuFlyoutItem? resetItem = null;
        if (!parameter.ReadOnly)
        {
            root.DoubleTapped += (_, e) =>
            {
                // Double-clicking a button, dropdown, switch or text box uses that control; it is not a reset.
                if (FromInteractiveControl(e.OriginalSource as DependencyObject, root)) { return; }
                Reset(parameter); e.Handled = true;
            };
            var menu = new MenuFlyout();
            if (valueButton is not null)
            {
                var editItem = new MenuFlyoutItem { Text = "Edit value…", Icon = new FontIcon { Glyph = "\uE70F" } };
                editItem.Click += (_, _) => { if (row is not null) { BeginInlineEdit(row); } };
                menu.Items.Add(editItem);
            }
            resetItem = new MenuFlyoutItem { Text = "Reset to default", Icon = new FontIcon { Glyph = "\uE777" } };
            resetItem.Click += (_, _) => Reset(parameter);
            menu.Items.Add(resetItem);
            root.ContextFlyout = menu;
        }

        row = new Row
        {
            Parameter = parameter,
            Root = root,
            Value = text,
            Changed = dot,
            Slider = slider,
            Toggle = toggle,
            Choice = choice,
            ValueButton = valueButton,
            Editor = editor,
            ResetItem = resetItem,
        };
        Show(row, value, currentText);
        return row;
    }

    private void BeginInlineEdit(Row row)
    {
        if (row.Editing || row.ValueButton is null || row.Editor is null) { return; }
        row.Editing = true;
        row.Editor.Text = PluginParameterKinds.FormatPercent(ValueOf(row.Parameter));
        row.ValueButton.Visibility = Visibility.Collapsed;
        row.Editor.Visibility = Visibility.Visible;
        row.Editor.Focus(FocusState.Programmatic);
        row.Editor.SelectAll();
    }

    private void CommitInlineEdit(Row row)
    {
        if (!row.Editing || row.Editor is null) { return; }
        var input = row.Editor.Text;
        CancelInlineEdit(row);
        if (PluginParameterKinds.TryParsePercent(input, row.Parameter.StepCount, out var parsed))
        {
            Edit(row.Parameter, parsed);
        }
    }

    private void CancelInlineEdit(Row row)
    {
        if (!row.Editing || row.ValueButton is null || row.Editor is null) { return; }
        row.Editing = false;
        row.Editor.Visibility = Visibility.Collapsed;
        row.ValueButton.Visibility = Visibility.Visible;
        row.Value.Text = TextOf(row.Parameter);
    }

    private static bool FromInteractiveControl(DependencyObject? element, DependencyObject stop)
    {
        for (; element is not null && element != stop; element = VisualTreeHelper.GetParent(element))
        {
            if (element is ButtonBase or ComboBox or TextBox or ToggleSwitch) { return true; }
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
            if (!row.Editing && text is not null && row.Value.Text != text) { row.Value.Text = text; }
            var changed = IsChanged(row.Parameter, value);
            row.Changed.Opacity = changed ? 1 : 0;
            if (row.ResetItem is { } reset) { reset.IsEnabled = changed; }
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
        string? immediate = null;
        if (parameter.StepCount == 1 || PluginParameterKinds.HasNamedSteps(parameter) || !_texts.ContainsKey(parameter.Id))
        {
            immediate = PluginParameterKinds.Display(parameter, value, null);
            _texts[parameter.Id] = immediate;
        }
        if (_rows.TryGetValue(parameter.Id, out var row)) { Show(row, value, immediate); }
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
                if (_values.TryGetValue(id, out var current))
                {
                    var display = _byId.TryGetValue(id, out var parameter)
                        ? PluginParameterKinds.Display(parameter, current, text)
                        : text;
                    if (!string.IsNullOrWhiteSpace(display)) { _texts[id] = display; }
                    if (_rows.TryGetValue(id, out var row)) { Show(row, current, display); }
                }
            }
            catch (EngineException error) { ShowStatus(error.Message); }
            catch (IOException) { }
            if (_pending.TryGetValue(id, out var latest) && latest == value) { _pending.Remove(id); }
        }
        if (_pending.Count > 0) { _send.Start(); }
    }
}
