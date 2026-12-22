using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Windows.System;

namespace MicChain.App;

/// <summary>Where a new preset's chain comes from.</summary>
internal enum PresetStart { Current, BuiltIn, Blank }

/// <summary>What the preset popover shows.</summary>
internal sealed record PresetPanelState(
    IReadOnlyList<string> Names,
    IReadOnlyDictionary<string, long>? Modified,
    string? Active,
    bool ActiveStarter,
    IReadOnlyList<string> Changes,
    bool Connected,
    bool CanManage);

/// <summary>
/// The active preset in one opaque rounded button: a preset glyph, its name in normal UI type,
/// a warm dot while the sound differs from it, and a chevron. The Mic page and the Mixer toolbar
/// each have one.
/// </summary>
internal sealed class PresetChip : UserControl
{
    private readonly TextBlock _name = TextStyles.Text("No preset", TextStyles.Body);
    private readonly FontIcon _icon = new()
    {
        Glyph = "\uE8F1",
        FontSize = 13,
        VerticalAlignment = VerticalAlignment.Center,
        Style = TextStyles.Get("TertiaryIconStyle"),
    };
    private readonly Border _dot;
    public Button Button { get; }

    public PresetChip(string automationId)
    {
        var theme = MixerTheme.Create();
        Resources.MergedDictionaries.Add(theme);
        _name.VerticalAlignment = VerticalAlignment.Center;
        _dot = new Border
        {
            Style = MixerTheme.Style(theme, "DirtyDotStyle"),
            VerticalAlignment = VerticalAlignment.Center,
            Visibility = Visibility.Collapsed,
        };
        var caret = new FontIcon
        {
            Glyph = "\uE70D",
            FontSize = 10,
            VerticalAlignment = VerticalAlignment.Center,
            Style = TextStyles.Get("TertiaryIconStyle"),
        };

        var grid = new Grid { ColumnSpacing = 8 };
        grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        grid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        grid.Children.Add(_icon);
        grid.Children.Add(_name); Grid.SetColumn(_name, 1);
        grid.Children.Add(_dot); Grid.SetColumn(_dot, 2);
        grid.Children.Add(caret); Grid.SetColumn(caret, 3);

        Button = new Button
        {
            Content = grid,
            Style = TextStyles.Get("DefaultButtonStyle"),
            Height = 32,
            Padding = new(10, 0, 10, 0),
            CornerRadius = new(8),
            BorderThickness = new(0),
            HorizontalAlignment = HorizontalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
        };
        AutomationProperties.SetAutomationId(Button, automationId);
        Content = Button;
        IsTabStop = false;
        Show(null, false, false);
    }

    public void Show(string? name, bool starter, bool dirty)
    {
        var loaded = name is not null;
        _name.Text = name ?? "No preset";
        _name.Style = TextStyles.Get(loaded ? TextStyles.Body : TextStyles.SecondaryBody);
        _name.FontWeight = loaded ? FontWeights.SemiBold : FontWeights.Normal;
        _dot.Visibility = dirty ? Visibility.Visible : Visibility.Collapsed;
        var what = name is null ? "No preset loaded" : starter ? $"Built-in preset {name}" : $"Preset {name}";
        var tip = dirty ? $"{what}, with unsaved changes. Ctrl+S saves." : $"{what}. Load, save or manage presets.";
        AutomationProperties.SetName(Button, dirty ? $"{what}, unsaved changes" : what);
        ToolTipService.SetToolTip(Button, tip);
    }
}

/// <summary>
/// The preset popover: search, what changed since the preset was loaded (with Revert), saved
/// presets with inline actions, clear empty and built-in choices in a uniform grid, and opaque
/// Save, Save as new, Import, Export and More controls. Save as new, rename and delete open
/// compact sheets in place. Raises events; the window talks to the engine.
/// </summary>
internal sealed class PresetPanel : UserControl
{
    private readonly ResourceDictionary _theme = MixerTheme.Create();
    private readonly Grid _root = new();
    private readonly StackPanel _list = new() { Spacing = 12 };
    private readonly StackPanel _sheet = new() { Spacing = 12, Visibility = Visibility.Collapsed };
    private readonly TextBox _search = new() { PlaceholderText = "Search presets", CornerRadius = new(8) };
    private readonly Border _changesCard;
    private readonly StackPanel _changes = new() { Spacing = 2 };
    private readonly TextBlock _noMatches = TextStyles.Text("No matching presets.", TextStyles.SecondaryCaption, wrap: true);
    private readonly StackPanel _savedSection = new() { Spacing = 8 };
    private readonly TextBlock _savedCount = TextStyles.Text("", TextStyles.SecondaryCaption);
    private readonly StackPanel _yours = new() { Spacing = 6 };
    private readonly StackPanel _builtInSection = new() { Spacing = 8 };
    private readonly Grid _builtIn = new() { ColumnSpacing = 8, RowSpacing = 8 };
    private readonly Button _save = ActionButton("Save as new…", accent: true, height: 34);
    private readonly Button _saveAs = ActionButton("Save as new…", accent: false, height: 34);
    private readonly Button _import = IconActionButton("\uE8B5", "Import", height: 34);
    private readonly Button _export = IconActionButton("\uEDE1", "Export", height: 34);
    private readonly Button _more = new()
    {
        Style = TextStyles.Get("DefaultButtonStyle"),
        Content = new FontIcon { Glyph = "\uE712", FontSize = 14 },
        Width = 36,
        Height = 34,
        Padding = new(0),
        CornerRadius = new(8),
        BorderThickness = new(0),
        Margin = new(8, 0, 0, 0),
    };
    private readonly TextBlock _result = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly ScrollViewer _scroll;
    private PresetPanelState _state = new([], null, null, false, [], false, false);

    // The sheet: save as new, rename or delete.
    private enum Sheet { None, SaveAs, Rename, Delete }
    private Sheet _mode;
    private string? _target;
    private readonly TextBlock _sheetTitle = TextStyles.Text("", TextStyles.BodyStrong);
    private readonly TextBox _name = new() { Header = "Name", MaxLength = 64, CornerRadius = new(8) };
    private readonly TextBlock _nameHint = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly SegmentedChoice _start = new() { Options = "Current|Built-in|Empty", Stretch = true, SelectedIndex = 0 };
    private readonly StackPanel _startRow = new() { Spacing = 6 };
    private readonly ComboBox _starter = new() { HorizontalAlignment = HorizontalAlignment.Stretch, CornerRadius = new(8), Visibility = Visibility.Collapsed };
    private readonly TextBlock _sheetNote = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly Button _confirm = ActionButton("Create", accent: true, height: 34);
    private readonly Button _cancel = ActionButton("Cancel", accent: false, height: 34);

    public event Action<string>? LoadRequested;
    public event Action<StarterPresets.Starter>? StarterRequested;
    public event Action? RevertRequested;
    public event Action? SaveRequested;
    public event Action<string, PresetStart, StarterPresets.Starter?>? SaveAsRequested;
    public event Action? ImportRequested;
    public event Action<string>? ExportRequested;
    public event Action<string, string>? RenameRequested;
    public event Action<string>? DuplicateRequested;
    public event Action<string>? DeleteRequested;

    /// <summary>An opaque 8px rounded borderless button matching yap's shared button palette.</summary>
    public static Button ActionButton(string label, bool accent = false, double height = 32) => new()
    {
        Content = label,
        Style = TextStyles.Get(accent ? "AccentButtonStyle" : "DefaultButtonStyle"),
        Height = height,
        Padding = new(12, 0, 12, 0),
        CornerRadius = new(8),
        BorderThickness = new(0),
        HorizontalAlignment = HorizontalAlignment.Stretch,
    };

    private static Button IconActionButton(string glyph, string label, double height = 34) => new()
    {
        Content = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Spacing = 6,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center,
            Children =
            {
                new FontIcon { Glyph = glyph, FontSize = 13, VerticalAlignment = VerticalAlignment.Center },
                new TextBlock { Text = label, VerticalAlignment = VerticalAlignment.Center },
            },
        },
        Style = TextStyles.Get("DefaultButtonStyle"),
        Height = height,
        Padding = new(12, 0, 12, 0),
        CornerRadius = new(8),
        BorderThickness = new(0),
        HorizontalAlignment = HorizontalAlignment.Stretch,
    };

    public PresetPanel()
    {
        Resources.MergedDictionaries.Add(_theme);
        Width = 352;
        AutomationProperties.SetAutomationId(_search, "PresetSearch");
        AutomationProperties.SetName(_search, "Search presets");
        _search.TextChanged += (_, _) => Render();

        // What changed since the preset was loaded.
        var changesTitle = TextStyles.Text("Unsaved changes", TextStyles.BodyStrong);
        changesTitle.VerticalAlignment = VerticalAlignment.Center;
        var revert = ActionButton("Revert", accent: false, height: 28);
        revert.HorizontalAlignment = HorizontalAlignment.Right;
        revert.Padding = new(10, 0, 10, 0);
        AutomationProperties.SetAutomationId(revert, "PresetRevert");
        ToolTipService.SetToolTip(revert, "Go back to the preset as it was saved");
        revert.Click += (_, _) => RevertRequested?.Invoke();
        var changesHeader = new Grid { ColumnSpacing = 8 };
        changesHeader.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        changesHeader.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var dot = new Border { Style = MixerTheme.Style(_theme, "DirtyDotStyle"), VerticalAlignment = VerticalAlignment.Center };
        var titleRow = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, VerticalAlignment = VerticalAlignment.Center, Children = { dot, changesTitle } };
        changesHeader.Children.Add(titleRow);
        changesHeader.Children.Add(revert); Grid.SetColumn(revert, 1);
        _changesCard = TranslucentCard(new StackPanel { Spacing = 8, Children = { changesHeader, _changes } });
        AutomationProperties.SetName(_changesCard, "Unsaved changes");

        // Sections inside the scroll area.
        var savedHeader = new Grid { ColumnSpacing = 8 };
        savedHeader.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        savedHeader.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        savedHeader.Children.Add(TextStyles.Text("Saved", TextStyles.BodyStrong));
        _savedCount.VerticalAlignment = VerticalAlignment.Center;
        savedHeader.Children.Add(_savedCount); Grid.SetColumn(_savedCount, 1);
        _savedSection.Children.Add(savedHeader);
        _savedSection.Children.Add(_yours);

        _builtIn.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        _builtIn.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        _builtInSection.Children.Add(TextStyles.Text("Built-in", TextStyles.BodyStrong));
        _builtInSection.Children.Add(_builtIn);

        _noMatches.Visibility = Visibility.Collapsed;
        _scroll = new ScrollViewer
        {
            Content = new StackPanel { Spacing = 14, Children = { _noMatches, _savedSection, _builtInSection } },
            MaxHeight = 320,
            HorizontalScrollMode = ScrollMode.Disabled,
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
            Padding = new(0, 0, 4, 0),
        };
        AutomationProperties.SetAutomationId(_scroll, "PresetPanel");

        // Footer: Save / Save as new on row 1, Import / Export / More on row 2.
        AutomationProperties.SetAutomationId(_save, "SavePresetButton");
        AutomationProperties.SetAutomationId(_saveAs, "SavePresetAsButton");
        AutomationProperties.SetAutomationId(_import, "ImportPresetButton");
        AutomationProperties.SetAutomationId(_export, "ExportPresetButton");
        AutomationProperties.SetAutomationId(_more, "PresetMore");
        AutomationProperties.SetName(_more, "More preset actions");
        ToolTipService.SetToolTip(_saveAs, "Save the current sound as a new preset (Ctrl+Shift+S)");
        ToolTipService.SetToolTip(_import, "Import a preset JSON file");
        _save.Click += (_, _) => SaveRequested?.Invoke();
        _saveAs.Click += (_, _) => OpenSaveAs();
        _import.Click += (_, _) => ImportRequested?.Invoke();
        _export.Click += (_, _) => { if (_state.Active is { } active && !_state.ActiveStarter) { ExportRequested?.Invoke(active); } };
        var menu = new MenuFlyout { Placement = FlyoutPlacementMode.TopEdgeAlignedRight };
        menu.Opening += (_, _) => FillMenu(menu, _state.ActiveStarter ? null : _state.Active, includeFileActions: false);
        _more.Flyout = menu;

        var primaryRow = new Grid { ColumnSpacing = 8 };
        primaryRow.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        primaryRow.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        primaryRow.Children.Add(_save);
        primaryRow.Children.Add(_saveAs); Grid.SetColumn(_saveAs, 1);

        var fileButtons = new Grid { ColumnSpacing = 8 };
        fileButtons.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        fileButtons.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        fileButtons.Children.Add(_import);
        fileButtons.Children.Add(_export); Grid.SetColumn(_export, 1);

        var secondaryRow = new Grid();
        secondaryRow.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        secondaryRow.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        secondaryRow.Children.Add(fileButtons);
        secondaryRow.Children.Add(_more); Grid.SetColumn(_more, 1);

        var footer = new StackPanel { Spacing = 8, Children = { primaryRow, secondaryRow } };
        _result.Visibility = Visibility.Collapsed;
        AutomationProperties.SetLiveSetting(_result, AutomationLiveSetting.Polite);
        AutomationProperties.SetAutomationId(_result, "PresetResult");

        _list.Children.Add(_search);
        _list.Children.Add(_changesCard);
        _list.Children.Add(_scroll);
        _list.Children.Add(footer);
        _list.Children.Add(_result);

        // The in-place sheet.
        AutomationProperties.SetAutomationId(_name, "PresetName");
        AutomationProperties.SetLiveSetting(_nameHint, AutomationLiveSetting.Polite);
        _name.TextChanged += (_, _) => UpdateSheet();
        _name.KeyDown += (_, e) =>
        {
            if (e.Key == VirtualKey.Enter && _confirm.IsEnabled) { e.Handled = true; Confirm(); }
        };
        AutomationProperties.SetName(_start, "Start from");
        _start.SelectionChanged += (_, _) => UpdateSheet();
        foreach (var starter in StarterPresets.All.Where(s => s.Chain.Effects.Count > 0)) { _starter.Items.Add(starter.Name); }
        if (_starter.Items.Count > 0) { _starter.SelectedIndex = 0; }
        AutomationProperties.SetName(_starter, "Built-in preset to start from");
        _starter.SelectionChanged += (_, _) => UpdateSheet();
        _startRow.Children.Add(TextStyles.Text("Start from", TextStyles.SecondaryCaption));
        _startRow.Children.Add(_start);
        _startRow.Children.Add(_starter);
        AutomationProperties.SetAutomationId(_confirm, "PresetSheetConfirm");
        _confirm.Click += (_, _) => Confirm();
        _cancel.Click += (_, _) => CloseSheet();
        var buttons = new Grid { ColumnSpacing = 8 };
        buttons.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        buttons.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        buttons.Children.Add(_confirm);
        buttons.Children.Add(_cancel); Grid.SetColumn(_cancel, 1);
        _sheet.Children.Add(_sheetTitle);
        _sheet.Children.Add(_name);
        _sheet.Children.Add(_nameHint);
        _sheet.Children.Add(_startRow);
        _sheet.Children.Add(_sheetNote);
        _sheet.Children.Add(buttons);
        // Esc leaves the sheet first, then the popover.
        _sheet.PreviewKeyDown += (_, e) =>
        {
            if (e.Key == VirtualKey.Escape && _mode != Sheet.None) { e.Handled = true; CloseSheet(); }
        };

        _root.Children.Add(_list);
        _root.Children.Add(_sheet);
        Content = _root;
    }

    private static Border TranslucentCard(UIElement child)
    {
        var card = TextStyles.Card(child);
        card.CornerRadius = new(10);
        card.Padding = new(12, 10, 12, 10);
        card.BorderThickness = new(0);
        return card;
    }

    /// <summary>Fits the popover inside narrow or short windows.</summary>
    public void Fit(double windowWidth, double windowHeight)
    {
        if (windowWidth > 0) { Width = Math.Clamp(windowWidth - 48, 260, 352); }
        if (windowHeight > 0) { _scroll.MaxHeight = Math.Clamp(windowHeight * 0.45, 160, 320); }
    }

    /// <summary>The control to focus when the popover opens.</summary>
    public Control InitialFocus => _mode == Sheet.None ? _search : _name;

    public bool SheetOpen => _mode != Sheet.None;

    public void Show(PresetPanelState state)
    {
        _state = state;
        Render();
        if (_mode != Sheet.None) { UpdateSheet(); }
    }

    /// <summary>A short confirmation under the buttons, such as "Saved voice."</summary>
    public void ShowResult(string message)
    {
        _result.Text = message;
        _result.Visibility = message.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    /// <summary>Back to the list with no sheet, an empty search and no old result.</summary>
    public void Reset()
    {
        CloseSheet();
        _search.Text = string.Empty;
        ShowResult(string.Empty);
    }

    private void Render()
    {
        var connected = _state.Connected;
        var filter = _search.Text.Trim();
        bool MatchText(string value) => filter.Length == 0 || value.Contains(filter, StringComparison.CurrentCultureIgnoreCase);

        _changesCard.Visibility = _state.Changes.Count > 0 && filter.Length == 0 ? Visibility.Visible : Visibility.Collapsed;
        _changes.Children.Clear();
        foreach (var line in _state.Changes.Take(5)) { _changes.Children.Add(TextStyles.Text(line, TextStyles.SecondaryCaption)); }
        if (_state.Changes.Count > 5) { _changes.Children.Add(TextStyles.Text($"and {_state.Changes.Count - 5} more", TextStyles.SecondaryCaption)); }

        _yours.Children.Clear();
        var now = DateTimeOffset.Now;
        var shownSaved = _state.Names.Where(MatchText).ToList();
        var shownStarters = StarterPresets.All.Where(s => MatchText(s.Name) || MatchText(StarterHint(s.Name))).ToList();

        _noMatches.Visibility = filter.Length > 0 && shownSaved.Count == 0 && shownStarters.Count == 0
            ? Visibility.Visible : Visibility.Collapsed;
        _savedSection.Visibility = filter.Length == 0 || shownSaved.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        _savedCount.Text = _state.Names.Count > 0 ? _state.Names.Count.ToString() : string.Empty;

        if (_state.Names.Count == 0 && filter.Length == 0)
        {
            var emptyTitle = TextStyles.Text("No saved presets yet", TextStyles.Body);
            emptyTitle.FontWeight = FontWeights.SemiBold;
            var emptyHint = TextStyles.Text("Save your current mic chain or import a preset file.", TextStyles.SecondaryCaption, wrap: true);
            _yours.Children.Add(TranslucentCard(new StackPanel { Spacing = 2, Children = { emptyTitle, emptyHint } }));
        }
        else
        {
            foreach (var name in shownSaved)
            {
                _yours.Children.Add(BuildSavedRow(name, now, connected));
            }
        }

        _builtInSection.Visibility = shownStarters.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        _builtIn.Children.Clear();
        _builtIn.RowDefinitions.Clear();
        var rows = (shownStarters.Count + 1) / 2;
        for (var r = 0; r < rows; r++) { _builtIn.RowDefinitions.Add(new() { Height = GridLength.Auto }); }
        for (var i = 0; i < shownStarters.Count; i++)
        {
            var starter = shownStarters[i];
            var tile = BuildStarterButton(starter, connected);
            Grid.SetRow(tile, i / 2);
            Grid.SetColumn(tile, i % 2);
            _builtIn.Children.Add(tile);
        }

        // Saving over a built-in is not possible: Save becomes Save as new.
        var saved = _state.Active is not null && !_state.ActiveStarter;
        _save.Content = saved ? "Save" : "Save as new…";
        _save.IsEnabled = connected;
        ToolTipService.SetToolTip(_save, saved ? $"Save changes to {_state.Active} (Ctrl+S)" : "Save the current sound as your own preset (Ctrl+S)");
        AutomationProperties.SetName(_save, saved ? $"Save to {_state.Active}" : "Save as new preset");
        _saveAs.Visibility = saved ? Visibility.Visible : Visibility.Collapsed;
        Grid.SetColumnSpan(_save, saved ? 1 : 2);
        _saveAs.IsEnabled = connected;

        _import.IsEnabled = connected;
        _export.IsEnabled = connected && saved;
        ToolTipService.SetToolTip(_export, saved ? $"Export {_state.Active} as a JSON file" : "Load a saved preset to export it");
        _more.Visibility = saved ? Visibility.Visible : Visibility.Collapsed;
        _more.IsEnabled = connected && saved;
    }

    private Grid BuildSavedRow(string preset, DateTimeOffset now, bool connected)
    {
        var active = !_state.ActiveStarter && _state.Active == preset;
        var dirty = active && _state.Changes.Count > 0;
        var age = _state.Modified?.TryGetValue(preset, out var ms) == true ? PresetDiff.Age(ms, now) : string.Empty;
        var subtitle = (active, dirty, age.Length > 0) switch
        {
            (true, true, _) => "Active · unsaved changes",
            (true, false, true) => $"Active · {age}",
            (true, false, false) => "Active",
            (false, _, true) => age,
            _ => "Saved preset",
        };

        var title = TextStyles.Text(preset, TextStyles.Body);
        if (active) { title.FontWeight = FontWeights.SemiBold; }
        var sub = TextStyles.Text(subtitle, TextStyles.SecondaryCaption);
        var text = new StackPanel { Spacing = 1, Children = { title, sub } };
        var mark = new Border
        {
            Style = MixerTheme.Style(_theme, active ? (dirty ? "DirtyDotStyle" : "OutSwatchStyle") : "MeterTrackStyle"),
            Width = 7,
            Height = 7,
            CornerRadius = new(3.5),
            VerticalAlignment = VerticalAlignment.Center,
        };
        var content = new Grid { ColumnSpacing = 10 };
        content.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        content.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        content.Children.Add(mark);
        content.Children.Add(text); Grid.SetColumn(text, 1);

        var loadButton = new Button
        {
            Content = content,
            Style = TextStyles.Get("DefaultButtonStyle"),
            Padding = new(12, 8, 12, 8),
            CornerRadius = new(8),
            BorderThickness = new(0),
            IsEnabled = connected,
            HorizontalAlignment = HorizontalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
            VerticalAlignment = VerticalAlignment.Stretch,
        };
        AutomationProperties.SetName(loadButton, active ? $"{preset}, loaded" : $"Load {preset}");
        ToolTipService.SetToolTip(loadButton, active ? "Loaded. Click to reload this preset." : $"Load {preset}");
        loadButton.Click += (_, _) => LoadRequested?.Invoke(preset);
        var context = new MenuFlyout();
        context.Opening += (_, _) => FillMenu(context, preset, includeFileActions: true, includeLoad: true);
        loadButton.ContextFlyout = context;

        var actionsButton = new Button
        {
            Content = new FontIcon { Glyph = "\uE712", FontSize = 14 },
            Style = TextStyles.Get("DefaultButtonStyle"),
            Width = 34,
            Padding = new(0),
            CornerRadius = new(8),
            BorderThickness = new(0),
            IsEnabled = connected,
            VerticalAlignment = VerticalAlignment.Stretch,
        };
        AutomationProperties.SetName(actionsButton, $"Actions for {preset}");
        ToolTipService.SetToolTip(actionsButton, $"Export, rename, duplicate or delete {preset}");
        var rowMenu = new MenuFlyout { Placement = FlyoutPlacementMode.BottomEdgeAlignedRight };
        rowMenu.Opening += (_, _) => FillMenu(rowMenu, preset, includeFileActions: true, includeLoad: false);
        actionsButton.Flyout = rowMenu;

        var row = new Grid { ColumnSpacing = 6 };
        row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        row.Children.Add(loadButton);
        row.Children.Add(actionsButton); Grid.SetColumn(actionsButton, 1);
        return row;
    }

    private Button BuildStarterButton(StarterPresets.Starter starter, bool connected)
    {
        var active = _state.ActiveStarter && _state.Active == starter.Name;
        var title = TextStyles.Text(starter.Name, TextStyles.Body);
        title.FontWeight = active ? FontWeights.SemiBold : FontWeights.Normal;
        var hint = TextStyles.Text(StarterHint(starter.Name), active ? TextStyles.Caption : TextStyles.SecondaryCaption);
        if (active) { hint.Opacity = 0.82; }
        var button = new Button
        {
            Content = new StackPanel { Spacing = 1, Children = { title, hint } },
            Style = TextStyles.Get(active ? "AccentButtonStyle" : "DefaultButtonStyle"),
            Padding = new(12, 8, 12, 8),
            CornerRadius = new(8),
            BorderThickness = new(0),
            IsEnabled = connected,
            HorizontalAlignment = HorizontalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Left,
        };
        AutomationProperties.SetName(button, active ? $"Built-in {starter.Name}, loaded" : $"Load built-in {starter.Name}");
        ToolTipService.SetToolTip(button, starter.Description);
        button.Click += (_, _) => StarterRequested?.Invoke(starter);
        return button;
    }

    private static string StarterHint(string name) => name switch
    {
        "Start fresh" => "No effects",
        "Clean voice" => "Clear and even",
        "Broadcast" => "Warm radio tone",
        "Podcast" => "Softer S sounds",
        "Noisy room" => "Noise removal",
        "Game chat" => "Cuts through mix",
        _ => "Built-in",
    };

    private static string Short(string name) => name.Length > 14 ? name[..13] + "…" : name;

    private void FillMenu(MenuFlyout menu, string? preset, bool includeFileActions, bool includeLoad = false)
    {
        menu.Items.Clear();
        MenuFlyoutItem Item(string text, string glyph, bool enabled, Action click)
        {
            var item = new MenuFlyoutItem { Text = text, Icon = new FontIcon { Glyph = glyph }, IsEnabled = enabled && _state.Connected };
            item.Click += (_, _) => click();
            menu.Items.Add(item);
            return item;
        }
        var named = preset is not null;
        if (includeLoad && named)
        {
            Item("Load", "\uE768", true, () => LoadRequested?.Invoke(preset!));
            menu.Items.Add(new MenuFlyoutSeparator());
        }
        if (includeFileActions)
        {
            Item(named ? $"Export {Short(preset!)}…" : "Export…", "\uEDE1", named, () => ExportRequested?.Invoke(preset!));
            menu.Items.Add(new MenuFlyoutSeparator());
        }
        Item("Rename…", "\uE8AC", named && _state.CanManage, () => OpenSheet(Sheet.Rename, preset));
        Item("Duplicate", "\uE8C8", named, () => DuplicateRequested?.Invoke(preset!));
        Item("Delete…", "\uE74D", named && _state.CanManage, () => OpenSheet(Sheet.Delete, preset));
        if (!named)
        {
            menu.Items.Add(new MenuFlyoutSeparator());
            menu.Items.Add(new MenuFlyoutItem { Text = _state.ActiveStarter ? "Built-in presets can't be renamed or deleted" : "Load a saved preset to manage it", IsEnabled = false });
        }
        else if (!_state.CanManage)
        {
            menu.Items.Add(new MenuFlyoutSeparator());
            menu.Items.Add(new MenuFlyoutItem { Text = "Restart yap to rename or delete presets", IsEnabled = false });
        }
    }

    // ---- Sheets ----------------------------------------------------------------------

    public void OpenSaveAs() => OpenSheet(Sheet.SaveAs, null);

    private void OpenSheet(Sheet mode, string? target)
    {
        _mode = mode;
        _target = target;
        _name.Visibility = mode == Sheet.Delete ? Visibility.Collapsed : Visibility.Visible;
        _startRow.Visibility = mode == Sheet.SaveAs ? Visibility.Visible : Visibility.Collapsed;
        switch (mode)
        {
            case Sheet.SaveAs:
                _sheetTitle.Text = "Save as new";
                _name.Text = _state.Active is { } active ? $"{active} copy" : "my voice";
                _start.SelectedIndex = 0;
                break;
            case Sheet.Rename:
                _sheetTitle.Text = $"Rename {target}";
                _name.Text = target ?? string.Empty;
                break;
            case Sheet.Delete:
                _sheetTitle.Text = $"Delete {target}?";
                break;
        }
        UpdateSheet();
        // Show the sheet and move focus into it before collapsing the list, so
        // focus never leaves the light-dismiss flyout.
        _sheet.Visibility = Visibility.Visible;
        if (mode == Sheet.Delete) { _cancel.Focus(FocusState.Programmatic); }
        else { _name.Focus(FocusState.Programmatic); }
        _list.Visibility = Visibility.Collapsed;
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
        {
            if (_mode == Sheet.Delete) { _cancel.Focus(FocusState.Programmatic); return; }
            if (_mode == Sheet.None) { return; }
            _name.Focus(FocusState.Programmatic);
            _name.SelectAll();
        });
    }

    private void CloseSheet()
    {
        var wasOpen = _mode != Sheet.None;
        _mode = Sheet.None;
        _list.Visibility = Visibility.Visible;
        if (wasOpen) { _search.Focus(FocusState.Programmatic); }
        _sheet.Visibility = Visibility.Collapsed;
        if (wasOpen) { DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () => _search.Focus(FocusState.Programmatic)); }
    }

    private void UpdateSheet()
    {
        if (_mode == Sheet.Delete)
        {
            _nameHint.Visibility = Visibility.Collapsed;
            _sheetNote.Text = "Its file is removed. This can't be undone; an exported copy can be imported again.";
            _confirm.Content = "Delete";
            _confirm.IsEnabled = _state.Connected;
            AutomationProperties.SetName(_confirm, $"Delete {_target}");
            return;
        }
        var name = PresetDiff.SaveName(_name.Text);
        var exists = name is not null && _state.Names.Contains(name) && name != _target;
        var hint = name is null ? "Use letters, digits, hyphens or underscores."
            : exists ? $"{name} already exists and will be replaced."
            : name != _name.Text.Trim() ? $"Saves as {name}" : string.Empty;
        _nameHint.Text = hint;
        _nameHint.Visibility = hint.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
        _nameHint.Style = exists ? MixerTheme.Style(_theme, "WarmTextStyle") : TextStyles.Get(TextStyles.SecondaryCaption);
        _starter.Visibility = _mode == Sheet.SaveAs && _start.SelectedIndex == 1 ? Visibility.Visible : Visibility.Collapsed;
        _sheetNote.Text = _mode switch
        {
            Sheet.SaveAs when _start.SelectedIndex == 0 => "Keeps your current effects, plugin settings included.",
            Sheet.SaveAs when _start.SelectedIndex == 1 => $"Starts from {_starter.SelectedItem as string ?? "a built-in preset"} and switches to it.",
            Sheet.SaveAs => "Starts with no effects and switches to it.",
            _ => "Its sound stays the same.",
        };
        _confirm.Content = exists ? "Replace" : _mode == Sheet.Rename ? "Rename" : "Create";
        _confirm.IsEnabled = _state.Connected && name is not null && (_mode != Sheet.Rename || name != _target);
    }

    private void Confirm()
    {
        if (!_confirm.IsEnabled) { return; }
        var mode = _mode;
        var target = _target;
        var name = PresetDiff.SaveName(_name.Text);
        CloseSheet();
        switch (mode)
        {
            case Sheet.SaveAs when name is not null:
                var start = _start.SelectedIndex switch { 1 => PresetStart.BuiltIn, 2 => PresetStart.Blank, _ => PresetStart.Current };
                var starter = start == PresetStart.BuiltIn ? StarterPresets.All.FirstOrDefault(s => s.Name == _starter.SelectedItem as string) : null;
                SaveAsRequested?.Invoke(name, start, starter);
                break;
            case Sheet.Rename when name is not null && target is not null:
                RenameRequested?.Invoke(target, name);
                break;
            case Sheet.Delete when target is not null:
                DeleteRequested?.Invoke(target);
                break;
        }
    }
}
