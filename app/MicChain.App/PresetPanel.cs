using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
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
/// The active preset in one chip: a mono PRESET label, its name, an orange dot while the sound
/// differs from it, and a caret. The Mic page and the Mixer toolbar each have one.
/// </summary>
internal sealed class PresetChip : UserControl
{
    private readonly TextBlock _name = TextStyles.Text("No preset", TextStyles.Body);
    private readonly Border _dot;
    public Button Button { get; }

    public PresetChip(string automationId)
    {
        var theme = MixerTheme.Create();
        Resources.MergedDictionaries.Add(theme);
        _name.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
        _name.VerticalAlignment = VerticalAlignment.Center;
        _dot = new Border { Style = MixerTheme.Style(theme, "DirtyDotStyle"), VerticalAlignment = VerticalAlignment.Center, Visibility = Visibility.Collapsed };
        var grid = new Grid { ColumnSpacing = 8 };
        grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        grid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var label = new TextBlock { Text = "PRESET", Style = MixerTheme.Style(theme, "MicroLabelStyle") };
        grid.Children.Add(label);
        grid.Children.Add(_name); Grid.SetColumn(_name, 1);
        grid.Children.Add(_dot); Grid.SetColumn(_dot, 2);
        var caret = new FontIcon { Glyph = "\uE70D", FontSize = 10, VerticalAlignment = VerticalAlignment.Center };
        grid.Children.Add(caret); Grid.SetColumn(caret, 3);
        Button = new Button
        {
            Content = grid, Height = 32, Padding = new(10, 0, 10, 0), CornerRadius = new(8),
            HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch,
        };
        Button.SizeChanged += (_, e) => label.Visibility = e.NewSize.Width >= 130 ? Visibility.Visible : Visibility.Collapsed;
        AutomationProperties.SetAutomationId(Button, automationId);
        Content = Button;
        IsTabStop = false;
        Show(null, false, false);
    }

    public void Show(string? name, bool starter, bool dirty)
    {
        _name.Text = name ?? "No preset";
        _name.Opacity = name is null ? 0.7 : 1;
        _dot.Visibility = dirty ? Visibility.Visible : Visibility.Collapsed;
        var what = name is null ? "No preset loaded" : starter ? $"Built-in preset {name}" : $"Preset {name}";
        var tip = dirty ? $"{what}, with unsaved changes. Ctrl+S saves." : $"{what}. Load, save or manage presets.";
        AutomationProperties.SetName(Button, dirty ? $"{what}, unsaved changes" : what);
        ToolTipService.SetToolTip(Button, tip);
    }
}

/// <summary>
/// The preset popover: search, what changed since the preset was loaded (with Revert), your
/// presets, the built-in ones as chips, and Save, Save as new and a menu to import, export,
/// rename, duplicate or delete. Save as new, rename and delete open small sheets in place.
/// Raises events; the window talks to the engine.
/// </summary>
internal sealed class PresetPanel : UserControl
{
    private readonly ResourceDictionary _theme = MixerTheme.Create();
    private readonly Grid _root = new();
    private readonly StackPanel _list = new() { Spacing = 12 };
    private readonly StackPanel _sheet = new() { Spacing = 12, Visibility = Visibility.Collapsed };
    private readonly TextBox _search = new() { PlaceholderText = "Search presets" };
    private readonly Border _changesCard;
    private readonly StackPanel _changes = new() { Spacing = 2 };
    private readonly StackPanel _yours = new() { Spacing = 0 };
    private readonly FlowPanel _builtIn = new() { Spacing = 6, LineSpacing = 6 };
    private readonly Button _save = new() { Style = TextStyles.Get("AccentButtonStyle"), HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly Button _saveAs = new() { Content = "Save as new…", HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly Button _more = new() { Content = new FontIcon { Glyph = "\uE712", FontSize = 14 }, Width = 36, Padding = new(0) };
    private readonly TextBlock _result = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly ScrollViewer _scroll;
    private PresetPanelState _state = new([], null, null, false, [], false, false);

    // The sheet: save as new, rename or delete.
    private enum Sheet { None, SaveAs, Rename, Delete }
    private Sheet _mode;
    private string? _target;
    private readonly TextBlock _sheetTitle = TextStyles.Text("", TextStyles.BodyStrong);
    private readonly TextBox _name = new() { Header = "Name", MaxLength = 64 };
    private readonly TextBlock _nameHint;
    private readonly SegmentedChoice _start = new() { Options = "Current|Built-in|Blank", Stretch = true, SelectedIndex = 0 };
    private readonly StackPanel _startRow = new() { Spacing = 6 };
    private readonly ComboBox _starter = new() { HorizontalAlignment = HorizontalAlignment.Stretch, Visibility = Visibility.Collapsed };
    private readonly TextBlock _sheetNote = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly Button _confirm = new() { Style = TextStyles.Get("AccentButtonStyle"), HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly Button _cancel = new() { Content = "Cancel", HorizontalAlignment = HorizontalAlignment.Stretch };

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

    public PresetPanel()
    {
        Resources.MergedDictionaries.Add(_theme);
        Width = 340;
        AutomationProperties.SetAutomationId(_search, "PresetSearch");
        AutomationProperties.SetName(_search, "Search presets");
        _search.TextChanged += (_, _) => Render();

        // What changed since the preset was loaded.
        var changesTitle = new TextBlock { Text = "UNSAVED CHANGES", Style = MixerTheme.Style(_theme, "MicroLabelStyle") };
        var revert = new Button { Content = "Revert", Padding = new(10, 3, 10, 4), HorizontalAlignment = HorizontalAlignment.Right };
        AutomationProperties.SetAutomationId(revert, "PresetRevert");
        ToolTipService.SetToolTip(revert, "Go back to the preset as it was saved");
        revert.Click += (_, _) => RevertRequested?.Invoke();
        var changesHeader = new Grid();
        changesHeader.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        changesHeader.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var dot = new Border { Style = MixerTheme.Style(_theme, "DirtyDotStyle"), Margin = new(0, 0, 8, 0) };
        var titleRow = new StackPanel { Orientation = Orientation.Horizontal, Children = { dot, changesTitle }, VerticalAlignment = VerticalAlignment.Center };
        changesHeader.Children.Add(titleRow);
        changesHeader.Children.Add(revert); Grid.SetColumn(revert, 1);
        _changesCard = new Border
        {
            Style = MixerTheme.Style(_theme, "StripStyle"), Padding = new(12, 10, 12, 10),
            Child = new StackPanel { Spacing = 8, Children = { changesHeader, _changes } },
        };
        AutomationProperties.SetName(_changesCard, "Unsaved changes");

        // Footer: Save to the active preset, Save as new, and a menu.
        AutomationProperties.SetAutomationId(_save, "SavePresetButton");
        AutomationProperties.SetAutomationId(_saveAs, "SavePresetAsButton");
        AutomationProperties.SetAutomationId(_more, "PresetMore");
        AutomationProperties.SetName(_more, "More preset actions");
        ToolTipService.SetToolTip(_saveAs, "Save the current sound as a new preset (Ctrl+Shift+S)");
        _save.Click += (_, _) => SaveRequested?.Invoke();
        _saveAs.Click += (_, _) => OpenSaveAs();
        var menu = new MenuFlyout { Placement = FlyoutPlacementMode.TopEdgeAlignedRight };
        menu.Opening += (_, _) => FillMenu(menu, _state.ActiveStarter ? null : _state.Active);
        _more.Flyout = menu;
        var footer = new Grid { ColumnSpacing = 6 };
        footer.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        footer.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        footer.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        footer.Children.Add(_save);
        footer.Children.Add(_saveAs); Grid.SetColumn(_saveAs, 1);
        footer.Children.Add(_more); Grid.SetColumn(_more, 2);
        _result.Visibility = Visibility.Collapsed;
        AutomationProperties.SetLiveSetting(_result, Microsoft.UI.Xaml.Automation.Peers.AutomationLiveSetting.Polite);
        AutomationProperties.SetAutomationId(_result, "PresetResult");

        _scroll = new ScrollViewer
        {
            Content = new StackPanel { Spacing = 12, Children = { Micro("YOURS"), _yours, Micro("BUILT-IN"), _builtIn } },
            MaxHeight = 300, HorizontalScrollMode = ScrollMode.Disabled, VerticalScrollBarVisibility = ScrollBarVisibility.Auto, Padding = new(0, 0, 10, 0),
        };
        AutomationProperties.SetAutomationId(_scroll, "PresetPanel");
        _list.Children.Add(_search);
        _list.Children.Add(_changesCard);
        _list.Children.Add(_scroll);
        _list.Children.Add(footer);
        _list.Children.Add(_result);

        // The sheet.
        _nameHint = new TextBlock { Style = MixerTheme.Style(_theme, "MicroLabelStyle"), TextWrapping = TextWrapping.Wrap };
        AutomationProperties.SetAutomationId(_name, "PresetName");
        AutomationProperties.SetLiveSetting(_nameHint, Microsoft.UI.Xaml.Automation.Peers.AutomationLiveSetting.Polite);
        _name.TextChanged += (_, _) => UpdateSheet();
        _name.KeyDown += (_, e) =>
        {
            if (e.Key == VirtualKey.Enter && _confirm.IsEnabled) { e.Handled = true; Confirm(); }
        };
        AutomationProperties.SetName(_start, "Start from");
        _start.SelectionChanged += (_, _) => UpdateSheet();
        foreach (var starter in StarterPresets.All) { _starter.Items.Add(starter.Name); }
        _starter.SelectedIndex = 0;
        AutomationProperties.SetName(_starter, "Built-in preset to start from");
        _starter.SelectionChanged += (_, _) => UpdateSheet();
        _startRow.Children.Add(Micro("START FROM"));
        _startRow.Children.Add(_start);
        _startRow.Children.Add(_starter);
        AutomationProperties.SetAutomationId(_confirm, "PresetSheetConfirm");
        _confirm.Click += (_, _) => Confirm();
        _cancel.Click += (_, _) => CloseSheet();
        var buttons = new Grid { ColumnSpacing = 6 };
        buttons.ColumnDefinitions.Add(new());
        buttons.ColumnDefinitions.Add(new());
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

    private TextBlock Micro(string text) => new() { Text = text, Style = MixerTheme.Style(_theme, "MicroLabelStyle") };

    /// <summary>Fits the popover inside narrow or short windows.</summary>
    public void Fit(double windowWidth, double windowHeight)
    {
        if (windowWidth > 0) { Width = Math.Clamp(windowWidth - 48, 240, 340); }
        if (windowHeight > 0) { _scroll.MaxHeight = Math.Clamp(windowHeight * 0.42, 140, 300); }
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
        bool Match(string name) => filter.Length == 0 || name.Contains(filter, StringComparison.CurrentCultureIgnoreCase);

        _changesCard.Visibility = _state.Changes.Count > 0 && filter.Length == 0 ? Visibility.Visible : Visibility.Collapsed;
        _changes.Children.Clear();
        foreach (var line in _state.Changes.Take(5)) { _changes.Children.Add(TextStyles.Text(line, TextStyles.Caption)); }
        if (_state.Changes.Count > 5) { _changes.Children.Add(TextStyles.Text($"and {_state.Changes.Count - 5} more", TextStyles.SecondaryCaption)); }

        _yours.Children.Clear();
        var now = DateTimeOffset.Now;
        var shown = _state.Names.Where(Match).ToList();
        if (shown.Count == 0)
        {
            _yours.Children.Add(TextStyles.Text(_state.Names.Count == 0 ? "No saved presets yet. Save your sound to keep it." : "No preset matches.", TextStyles.SecondaryCaption, wrap: true));
        }
        foreach (var name in shown)
        {
            var preset = name;
            var active = !_state.ActiveStarter && _state.Active == name;
            var age = _state.Modified?.TryGetValue(name, out var ms) == true ? PresetDiff.Age(ms, now) : string.Empty;
            var title = TextStyles.Text(name, TextStyles.Body);
            if (active) { title.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold; }
            var sub = TextStyles.Text(age.Length > 0 ? $"Mic chain · {age}" : "Mic chain", TextStyles.SecondaryCaption);
            var text = new StackPanel { Children = { title, sub } };
            var mark = new Border { Style = MixerTheme.Style(_theme, active ? (_state.Changes.Count > 0 ? "DirtyDotStyle" : "OutSwatchStyle") : "MeterTrackStyle"), Width = 7, Height = 7, CornerRadius = new(3.5), VerticalAlignment = VerticalAlignment.Center };
            var grid = new Grid { ColumnSpacing = 10 };
            grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            grid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            grid.Children.Add(mark);
            grid.Children.Add(text); Grid.SetColumn(text, 1);
            var row = new Button
            {
                Content = grid, Style = TextStyles.Get("QuietButtonStyle"), Padding = new(8, 5, 8, 6), IsEnabled = connected,
                HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch,
            };
            AutomationProperties.SetName(row, active ? $"{name}, loaded" : $"Load {name}");
            ToolTipService.SetToolTip(row, active ? "Loaded. Click to load it again; right-click for more." : "Load this preset. Right-click for more.");
            row.Click += (_, _) => LoadRequested?.Invoke(preset);
            var context = new MenuFlyout();
            context.Opening += (_, _) => FillMenu(context, preset, load: true);
            row.ContextFlyout = context;
            _yours.Children.Add(row);
        }

        _builtIn.Children.Clear();
        foreach (var starter in StarterPresets.All.Where(s => Match(s.Name)))
        {
            var choice = starter;
            var active = _state.ActiveStarter && _state.Active == starter.Name;
            var chip = new Button
            {
                Content = starter.Name, Padding = new(10, 3, 10, 4), CornerRadius = new(12), FontSize = 12, IsEnabled = connected,
                Style = active ? TextStyles.Get("AccentButtonStyle") : TextStyles.Get("DefaultButtonStyle"),
            };
            AutomationProperties.SetName(chip, active ? $"Built-in {starter.Name}, loaded" : $"Load built-in {starter.Name}");
            ToolTipService.SetToolTip(chip, starter.Description);
            chip.Click += (_, _) => StarterRequested?.Invoke(choice);
            _builtIn.Children.Add(chip);
        }

        // Saving over a built-in is not possible: Save becomes Save as new.
        var saved = _state.Active is not null && !_state.ActiveStarter;
        _save.Content = saved ? $"Save to {Short(_state.Active!)}" : "Save as new…";
        _save.IsEnabled = connected;
        ToolTipService.SetToolTip(_save, saved ? $"Save the current sound to {_state.Active} (Ctrl+S)" : "Built-in presets can't change: save the sound as your own (Ctrl+S)");
        AutomationProperties.SetName(_save, saved ? $"Save to {_state.Active}" : "Save as new preset");
        _saveAs.Visibility = saved ? Visibility.Visible : Visibility.Collapsed;
        Grid.SetColumnSpan(_save, saved ? 1 : 2);
        _saveAs.IsEnabled = connected;
        _more.IsEnabled = connected;
    }

    private static string Short(string name) => name.Length > 14 ? name[..13] + "…" : name;

    private void FillMenu(MenuFlyout menu, string? preset, bool load = false)
    {
        menu.Items.Clear();
        MenuFlyoutItem Item(string text, string glyph, bool enabled, Action click)
        {
            var item = new MenuFlyoutItem { Text = text, Icon = new FontIcon { Glyph = glyph }, IsEnabled = enabled && _state.Connected };
            item.Click += (_, _) => click();
            menu.Items.Add(item);
            return item;
        }
        if (load && preset is not null) { Item("Load", "\uE768", true, () => LoadRequested?.Invoke(preset)); menu.Items.Add(new MenuFlyoutSeparator()); }
        Item("Import file…", "\uE8B5", true, () => ImportRequested?.Invoke());
        var named = preset is not null;
        Item(named ? $"Export {Short(preset!)}…" : "Export…", "\uEDE1", named, () => ExportRequested?.Invoke(preset!));
        menu.Items.Add(new MenuFlyoutSeparator());
        Item("Rename…", "\uE8AC", named && _state.CanManage, () => OpenSheet(Sheet.Rename, preset));
        Item("Duplicate", "\uE8C8", named, () => DuplicateRequested?.Invoke(preset!));
        Item("Delete…", "\uE74D", named && _state.CanManage, () => OpenSheet(Sheet.Delete, preset));
        if (!named)
        {
            menu.Items.Add(new MenuFlyoutSeparator());
            menu.Items.Add(new MenuFlyoutItem { Text = _state.ActiveStarter ? "Built-in presets can't be renamed or deleted" : "Load a preset of yours to export or rename it", IsEnabled = false });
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
        _nameHint.Visibility = Visibility.Visible;
        _nameHint.Text = name is null ? "USE LETTERS OR DIGITS"
            : exists ? $"“{name}” EXISTS · REPLACE IT?"
            : name != _name.Text.Trim() ? $"SAVED AS {name}" : string.Empty;
        _nameHint.Style = MixerTheme.Style(_theme, exists ? "WarmMicroStyle" : "MicroLabelStyle");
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
