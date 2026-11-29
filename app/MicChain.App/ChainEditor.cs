using System.Collections.ObjectModel;
using MicChain.EngineClient;
using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Media;
using Windows.Graphics;

namespace MicChain.App;

/// <summary>What the chain editor shows: list and editor side by side, one of them, or neither (another view covers the area).</summary>
public enum ChainView { Split, List, Editor, Hidden }

/// <summary>
/// The live chain: a reorderable effect list beside a resizable editor pane.
/// Built-in effects show their graphical editor in the pane; plugins show their
/// own editor window embedded there. Effect models survive pop-out windows.
/// The list sits on the window material like a sidebar; the pane is glass.
/// </summary>
public sealed class ChainEditor : UserControl
{
    private sealed class Model
    {
        public required EffectConfig Value;
        public Window? Window;
        public Action? Reflow;
        public WindowAppearance? Appearance;
        public bool Closing;
        public EffectEditorView? Editor;
        public ToggleSwitch? Enabled;
        public TextBlock? Summary;
        public FontIcon? Status;
        public Button? More;
        public FrameworkElement? Icon;
        public FontIcon? Chevron;
        public bool Hovered;
        public MenuFlyoutItem? Retry;
        /// <summary>The plugin's editor is in its own window (plugin effects only).</summary>
        public bool SeparateWindow;
        /// <summary>Show yap's parameter list instead of the plugin's editor.</summary>
        public bool ShowParameters;
        public bool IsPlugin => Value.Kind == EffectKind.Plugin && Value.Plugin is not null;
    }

    private const double MinListWidth = 240;

    private readonly List<Model> _effects = [];
    private readonly ObservableCollection<Grid> _rows = [];
    private readonly ListView _list = new()
    {
        SelectionMode = ListViewSelectionMode.Single, CanReorderItems = true, CanDragItems = true, AllowDrop = true,
        // Items keep 8 px inner padding; the negative margin lines their content
        // up with the heading above them, and the selection highlight reaches a
        // little past it, like a sidebar.
        Margin = new(-8, 0, -8, 0),
    };
    private readonly Grid _root = new();
    private readonly Grid _listPanel = new() { RowSpacing = 8 };
    /// <summary>The list has no card: it sits on the window material, like a sidebar.</summary>
    private readonly Border _listCard = new() { Padding = new(0, 12, 0, 0) };
    private ChainView _view = ChainView.Split;
    private readonly Splitter _splitter = new();
    private readonly Border _pane = TextStyles.Card();
    private readonly ContentControl _paneHeader = new() { HorizontalContentAlignment = HorizontalAlignment.Stretch };
    private readonly ContentControl _paneBody = new() { HorizontalContentAlignment = HorizontalAlignment.Stretch, VerticalContentAlignment = VerticalAlignment.Stretch };
    private readonly ToggleButton _bypass = new()
    {
        Content = new FontIcon { Glyph = "\uE7E8", FontSize = 16 }, Width = 32, Height = 32, Padding = new(0), CornerRadius = new(8),
        Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent), BorderThickness = new(0),
    };
    private readonly TextBlock _count = TextStyles.Text("", TextStyles.SecondaryCaption);
    private readonly TextBlock _pluginLatency = TextStyles.Text("", TextStyles.SecondaryCaption);
    private readonly StackPanel _empty = new() { Spacing = 4, Margin = new(0, 16, 0, 0), Visibility = Visibility.Collapsed };
    private readonly Button _add = new() { Width = 32, Height = 32 };
    private readonly Flyout _addFlyout = new() { Placement = FlyoutPlacementMode.BottomEdgeAlignedLeft };
    private readonly EffectBrowser _browser = new();
    private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromMilliseconds(180) };
    private PluginEditorHost? _host;
    private PluginControlsView? _parameters;
    private Dictionary<string, PluginStatus> _pluginStatus = [];
    private bool _supportsPluginRetry;
    private Model? _selected;
    private bool _showing, _comfortable, _surfaceActive = true, _syncingSelection;
    private int _overlays;
    private double _width = 900;
    private double _listWidth = 340;
    private double? _activeSampleRate;
    private UiPreferences _preferences = new();
    private bool _highContrast;
    private Windows.UI.Color _contrastBackground;
    private IReadOnlyList<PluginCatalogEntry> _catalog = [];

    /// <summary>The user changed the chain here or in a popped-out editor.</summary>
    public event EventHandler<ChainConfig>? DraftEdited;
    /// <summary>No edit for the debounce interval after the last one.</summary>
    public event EventHandler? EditDebounced;
    /// <summary>Something to tell the user, such as a plugin window that could not open.</summary>
    public event EventHandler<string>? Message;
    /// <summary>The user wants to scan for plugins.</summary>
    public event EventHandler? ScanRequested;
    public event EventHandler<string>? PluginRetryRequested;
    /// <summary>The user dragged the divider; the new list width is worth saving.</summary>
    public event EventHandler<double>? ListWidthChanged;
    /// <summary>In the List view, the user opened an effect (click, tap or Enter) to edit it.</summary>
    public event EventHandler? EditRequested;

    /// <summary>Split shows list and editor side by side; List and Editor show one of them (narrow windows).</summary>
    public ChainView View
    {
        get => _view;
        set
        {
            if (_view == value) { return; }
            _view = value; ApplyLayout();
            // Rows stay as they are (rebuilding them would drop their automation peers); only the chevron changes.
            foreach (var model in _effects) { if (model.Chevron is { } chevron) { chevron.Visibility = value == ChainView.List ? Visibility.Visible : Visibility.Collapsed; } }
        }
    }

    /// <summary>Engine access for plugin effects; null while disconnected.</summary>
    public IPluginBridge? Plugins { get; set; }
    public bool PreferPopOut { get; set; }
    public double InterfaceScale { get; private set; } = 1;

    public IReadOnlyList<PluginCatalogEntry> AvailablePlugins
    {
        get => _catalog;
        set { _catalog = value; _browser.SetPlugins(value); }
    }

    public double? ActiveSampleRate
    {
        get => _activeSampleRate;
        set { if (_activeSampleRate == value) { return; } _activeSampleRate = value; foreach (var model in _effects) { model.Editor?.SetSampleRate(value); } }
    }

    /// <summary>False while Settings covers the mixer; embedded editors hide.</summary>
    public bool IsSurfaceActive
    {
        get => _surfaceActive;
        set { if (_surfaceActive != value) { _surfaceActive = value; UpdateSuspension(); } }
    }

    public bool Comfortable { get => _comfortable; set { if (_comfortable != value) { _comfortable = value; RenderRows(); } } }

    /// <summary>Available width in logical pixels; bounds the list width and labels the pane's buttons.</summary>
    public double LogicalWidth { get => _width; set { if (Math.Abs(_width - value) > 1) { _width = value; ApplyLayout(); RenderPaneHeader(); } } }

    public double ListWidth
    {
        get => _listWidth;
        set { _listWidth = Math.Max(MinListWidth, value); ApplyLayout(); }
    }

    public ChainEditor()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch; VerticalContentAlignment = VerticalAlignment.Stretch;
        BuildListPanel();
        BuildPane();
        _splitter.Dragged += (_, delta) => { ListWidth = _listWidth + delta; };
        _splitter.Finished += (_, _) => ListWidthChanged?.Invoke(this, _listWidth);
        _listCard.Child = _listPanel;
        _root.Children.Add(_listCard); _root.Children.Add(_splitter); _root.Children.Add(_pane);
        Content = _root;
        _timer.Tick += (_, _) => { _timer.Stop(); EditDebounced?.Invoke(this, EventArgs.Empty); };
        ApplyLayout(); RenderRows(); RenderPane();
    }

    private void BuildListPanel()
    {
        _listPanel.RowDefinitions.Add(new() { Height = GridLength.Auto });
        _listPanel.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        // Same 40 px header height as the editor pane, so both titles line up.
        var header = new Grid { ColumnSpacing = 8, MinHeight = 40 };
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        header.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var title = TextStyles.Text("Effects", TextStyles.Subtitle);
        title.VerticalAlignment = VerticalAlignment.Center;
        header.Children.Add(title);
        _count.VerticalAlignment = VerticalAlignment.Center;
        _count.Margin = new(0, 4, 0, 0);
        header.Children.Add(_count); Grid.SetColumn(_count, 1);
        AutomationProperties.SetAutomationId(_bypass, "ChainBypass");
        AutomationProperties.SetName(_bypass, "Bypass chain");
        ToolTipService.SetToolTip(_bypass, "Bypass the whole chain");
        _bypass.Checked += (_, _) => EditChanged();
        _bypass.Unchecked += (_, _) => EditChanged();
        header.Children.Add(_bypass); Grid.SetColumn(_bypass, 2);
        // A plain plus in the accent colour: the one primary action of the list.
        _add.Content = new FontIcon { Glyph = "\uE710", FontSize = 16, Style = TextStyles.Get("EffectIconStyle") };
        _add.Style = TextStyles.Get("QuietButtonStyle");
        ToolTipService.SetToolTip(_add, "Add an effect or plugin");
        AutomationProperties.SetAutomationId(_add, "AddEffect");
        AutomationProperties.SetName(_add, "Add effect");
        var presenter = new Style(typeof(FlyoutPresenter)) { BasedOn = TextStyles.Get("DefaultFlyoutPresenterStyle") };
        presenter.Setters.Add(new Setter(Control.PaddingProperty, new Thickness(12)));
        presenter.Setters.Add(new Setter(ScrollViewer.HorizontalScrollBarVisibilityProperty, ScrollBarVisibility.Disabled));
        presenter.Setters.Add(new Setter(ScrollViewer.VerticalScrollBarVisibilityProperty, ScrollBarVisibility.Disabled));
        presenter.Setters.Add(new Setter(ScrollViewer.HorizontalScrollModeProperty, ScrollMode.Disabled));
        presenter.Setters.Add(new Setter(ScrollViewer.VerticalScrollModeProperty, ScrollMode.Disabled));
        _addFlyout.FlyoutPresenterStyle = presenter;
        _addFlyout.Content = _browser;
        _addFlyout.Opening += (_, _) =>
        {
            Overlay(true);
            if (XamlRoot is { } xr)
            {
                var height = xr.Size.Height / InterfaceScale;
                var top = _add.TransformToVisual(null).TransformPoint(new(0, 0)).Y / InterfaceScale;
                var below = height - top - _add.ActualHeight;
                var above = below < 300 && top > below;
                _addFlyout.Placement = above ? FlyoutPlacementMode.TopEdgeAlignedLeft : FlyoutPlacementMode.BottomEdgeAlignedLeft;
                _browser.FitViewport(xr.Size.Width / InterfaceScale, above ? top : below);
            }
            _browser.Reset();
        };
        _addFlyout.Opened += (_, _) => _browser.FocusSearch();
        _addFlyout.Closed += (_, _) => Overlay(false);
        _add.Flyout = _addFlyout;
        header.Children.Add(_add); Grid.SetColumn(_add, 3);
        AutomationProperties.SetAutomationId(_pluginLatency, "PluginChainLatency");
        ToolTipService.SetToolTip(_pluginLatency, "Delay reported by the active plugins");
        _pluginLatency.Visibility = Visibility.Collapsed;
        var heading = new StackPanel { Children = { header, _pluginLatency } };
        _listPanel.Children.Add(heading);
        _browser.Chosen += (_, value) => { _addFlyout.Hide(); AddEffect(value); };
        _browser.ScanRequested += (_, _) => { _addFlyout.Hide(); ScanRequested?.Invoke(this, EventArgs.Empty); };

        _list.Resources["ListViewItemCornerRadius"] = new CornerRadius(8);
        // A soft highlight marks the selected row; no accent bar beside it.
        _list.Resources["ListViewItemSelectionIndicatorVisualEnabled"] = false;
        var item = new Style(typeof(ListViewItem)) { BasedOn = TextStyles.Get("DefaultListViewItemStyle") };
        item.Setters.Add(new Setter(Control.PaddingProperty, new Thickness(8, 0, 8, 0)));
        item.Setters.Add(new Setter(Control.CornerRadiusProperty, new CornerRadius(8)));
        item.Setters.Add(new Setter(FrameworkElement.MarginProperty, new Thickness(0, 2, 0, 2)));
        item.Setters.Add(new Setter(Control.HorizontalContentAlignmentProperty, HorizontalAlignment.Stretch));
        _list.ItemContainerStyle = item;
        _list.ItemsSource = _rows;
        AutomationProperties.SetName(_list, "Effects");
        _list.SelectionChanged += (_, _) =>
        {
            if (_syncingSelection) { return; }
            _selected = (_list.SelectedItem as Grid)?.Tag as Model;
            UpdateRowActions();
            RenderPane();
        };
        _list.KeyDown += (_, e) =>
        {
            // Buttons and switches in a row retain their own Enter behavior.
            if (e.Key != Windows.System.VirtualKey.Enter || _selected is not { } model || FromRowControl(e.OriginalSource, _list)) { return; }
            if (_view == ChainView.List) { EditRequested?.Invoke(this, EventArgs.Empty); e.Handled = true; }
            else if (PreferPopOut) { OpenSeparately(model); e.Handled = true; }
        };
        _list.DragItemsCompleted += (_, _) => AdoptRowOrder();
        // Screen readers and UI Automation read the item container, not the panel inside it.
        _list.ContainerContentChanging += (_, e) => { if (e.Item is Grid row) { AutomationProperties.SetName(e.ItemContainer, AutomationProperties.GetName(row)); } };
        var listArea = new Grid();
        listArea.Children.Add(_list);
        _empty.Children.Add(TextStyles.Text("Your microphone, without the noise.", TextStyles.BodyStrong, wrap: true));
        _empty.Children.Add(TextStyles.Text("Add an effect to start your chain. Drag effects to reorder them.", TextStyles.SecondaryBody, wrap: true));
        listArea.Children.Add(_empty);
        _listPanel.Children.Add(listArea); Grid.SetRow(listArea, 1);
    }

    private void BuildPane()
    {
        var grid = new Grid { RowSpacing = 16 };
        grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        grid.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        grid.Children.Add(_paneHeader);
        grid.Children.Add(_paneBody); Grid.SetRow(_paneBody, 1);
        _pane.Child = grid;
    }

    private void ApplyLayout()
    {
        _root.ColumnDefinitions.Clear(); _root.RowDefinitions.Clear();
        if (_view == ChainView.Split)
        {
            var max = Math.Max(MinListWidth, _width * 0.55);
            _listWidth = Math.Clamp(_listWidth, MinListWidth, max);
            _root.ColumnDefinitions.Add(new() { Width = new(_listWidth) });
            _root.ColumnDefinitions.Add(new() { Width = new(16) });
            _root.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            Grid.SetColumn(_listCard, 0); Grid.SetColumn(_splitter, 1); Grid.SetColumn(_pane, 2);
        }
        else
        {
            // One view fills the area; the window's segmented control switches.
            Grid.SetColumn(_listCard, 0); Grid.SetColumn(_splitter, 0); Grid.SetColumn(_pane, 0);
        }
        _listCard.Padding = new(0, _view == ChainView.Split ? 12 : 0, 0, 0);
        _listCard.Visibility = _view is ChainView.Split or ChainView.List ? Visibility.Visible : Visibility.Collapsed;
        _pane.Visibility = _view is ChainView.Split or ChainView.Editor ? Visibility.Visible : Visibility.Collapsed;
        _splitter.Visibility = _view == ChainView.Split ? Visibility.Visible : Visibility.Collapsed;
        UpdateSuspension();
    }

    /// <summary>True when the event started on a button or switch inside a row.</summary>
    private static bool FromRowControl(object source, DependencyObject stop)
    {
        for (var element = source as DependencyObject; element is not null && element != stop; element = VisualTreeHelper.GetParent(element))
        {
            if (element is ButtonBase or ToggleSwitch) { return true; }
        }
        return false;
    }

    /// <summary>A row's actions button shows on the selected row, on hover and with keyboard focus.</summary>
    private void UpdateRowActions()
    {
        foreach (var model in _effects)
        {
            if (model.More is { } more)
            {
                more.Opacity = model.Hovered || ReferenceEquals(model, _selected) || more.FocusState != FocusState.Unfocused ? 1 : 0;
            }
        }
    }

    public void ApplyPresentation(ElementTheme theme, double scale, UiPreferences preferences, bool highContrast, Windows.UI.Color contrastBackground)
    {
        InterfaceScale = scale;
        _preferences = preferences; _highContrast = highContrast; _contrastBackground = contrastBackground;
        foreach (var model in _effects)
        {
            model.Editor?.SetHighContrast(highContrast);
            if (!model.Closing && model.Window?.Content is FrameworkElement control && control.IsLoaded && control.XamlRoot is not null)
            {
                control.RequestedTheme = theme;
                model.Appearance?.Apply(control, preferences, theme == ElementTheme.Light, highContrast, contrastBackground);
                model.Reflow?.Invoke();
            }
        }
    }

    // ---- Chain state ---------------------------------------------------

    /// <summary>Shows a chain the draft owner replaced; not an edit, so nothing is sent.</summary>
    public void ShowDraft(ChainConfig chain)
    {
        _timer.Stop();
        _showing = true;
        try
        {
            var selectedIndex = _selected is null ? -1 : _effects.IndexOf(_selected);
            CloseEditors(); _effects.Clear();
            _bypass.IsChecked = chain.Bypassed;
            _effects.AddRange(chain.Effects.Select(value => new Model { Value = value }));
            _selected = selectedIndex >= 0 && selectedIndex < _effects.Count ? _effects[selectedIndex] : _effects.FirstOrDefault();
            RenderRows(); RenderPane();
        }
        finally { _showing = false; }
    }

    public void CloseEditors()
    {
        foreach (var model in _effects.ToArray())
        {
            model.Closing = true; model.Window?.Close();
            if (model.SeparateWindow && model.Value.Plugin is { } plugin) { _ = Plugins?.CloseEditorAsync(plugin.Id); }
        }
        _paneBody.Content = null; _host = null; _parameters = null;
    }

    private void EditChanged()
    {
        if (_showing) { return; }
        DraftEdited?.Invoke(this, new(_bypass.IsChecked == true, _effects.Select(e => e.Value).ToArray()));
        _timer.Stop(); _timer.Start();
    }

    /// <summary>Adds an effect to the end of the chain and selects it.</summary>
    public void Add(EffectConfig value) => AddEffect(value);

    private void AddEffect(EffectConfig value)
    {
        if (_effects.Count >= 16) { Message?.Invoke(this, "A chain holds at most 16 effects."); return; }
        var model = new Model { Value = value };
        _effects.Add(model); _selected = model; RenderRows(); RenderPane(); EditChanged();
    }

    private void Remove(Model model)
    {
        var index = _effects.IndexOf(model);
        _effects.Remove(model); model.Closing = true; model.Window?.Close();
        if (model.SeparateWindow && model.Value.Plugin is { } plugin) { _ = Plugins?.CloseEditorAsync(plugin.Id); }
        if (ReferenceEquals(_selected, model)) { _selected = _effects.Count == 0 ? null : _effects[Math.Clamp(index, 0, _effects.Count - 1)]; }
        RenderRows(); RenderPane(); EditChanged();
    }

    private void Move(Model model, int step)
    {
        var index = _effects.IndexOf(model); var next = index + step;
        if (next < 0 || next >= _effects.Count) { return; }
        _effects.RemoveAt(index); _effects.Insert(next, model); RenderRows(); EditChanged();
    }

    /// <summary>After a drag, the list's order becomes the chain's order.</summary>
    private void AdoptRowOrder()
    {
        var order = _rows.Select(row => (Model)row.Tag).ToList();
        if (order.SequenceEqual(_effects)) { return; }
        _effects.Clear(); _effects.AddRange(order);
        RenderRows(); EditChanged();
    }

    private void UpdateEffect(Model model, EffectConfig value)
    {
        // A popped-out editor of a replaced chain can still report a value while it closes.
        if (model.Value == value || !_effects.Contains(model)) { return; }
        model.Value = value;
        if (model.Enabled is { } enabled) { enabled.IsOn = value.Enabled; }
        if (model.Summary is { } summary) { summary.Text = Summary(model); if (summary.Parent is UIElement text) { text.Opacity = value.Enabled ? 1 : 0.55; } }
        if (model.Icon is { } icon) { icon.Opacity = value.Enabled ? 1 : 0.45; }
        model.Editor?.Show(value);
        if (ReferenceEquals(model, _selected)) { RenderPaneHeader(); }
        EditChanged();
    }

    // ---- Plugin state from the engine ------------------------------------

    public void ShowPluginStatus(AudioState state, bool supportsRetry)
    {
        var id = _selected?.Value.Plugin?.Id;
        var before = id is null ? null : _pluginStatus.GetValueOrDefault(id);
        var retryChanged = _supportsPluginRetry != supportsRetry;
        _supportsPluginRetry = supportsRetry;
        _pluginStatus = (state.Plugins ?? []).ToDictionary(status => status.Id);
        var latency = PluginPresentation.ChainLatency(state.PluginLatencySamples, state.Streams?.SampleRate);
        _pluginLatency.Text = latency ?? "";
        _pluginLatency.Visibility = latency is null ? Visibility.Collapsed : Visibility.Visible;
        foreach (var model in _effects.Where(model => model.IsPlugin)) { UpdateRowStatus(model); }
        if (id is null) { return; }
        var after = _pluginStatus.GetValueOrDefault(id);
        if (before?.Loaded != after?.Loaded || before?.Error != after?.Error ||
            before?.Quarantined != after?.Quarantined || (retryChanged && after?.Quarantined == true))
        {
            RenderPane();
        }
        else if (before?.LatencySamples != after?.LatencySamples) { RenderPaneHeader(); }
    }

    public void ApplyPluginParameters(PluginParametersChanged change)
    {
        if (_parameters?.Id == change.Id) { _parameters.Apply(change); }
    }

    public void SetPluginEditorOpen(string id, bool open, bool embedded)
    {
        foreach (var model in _effects.Where(model => model.Value.Plugin?.Id == id))
        {
            var separate = open && !embedded;
            if (embedded || model.SeparateWindow == separate) { continue; }
            model.SeparateWindow = separate;
            UpdateRowStatus(model);
            if (ReferenceEquals(model, _selected)) { RenderPane(); }
        }
    }

    public void ResizePluginEditor(string id, int width, int height)
    {
        if (_host?.Id == id) { _host.Resize(width, height); }
    }

    /// <summary>A popup from elsewhere in the window (a dropdown, Presets) opened or closed.</summary>
    public void SetOverlayOpen(bool open) => Overlay(open);

    private void Overlay(bool open)
    {
        _overlays = Math.Max(0, _overlays + (open ? 1 : -1));
        UpdateSuspension();
    }

    private void UpdateSuspension()
    {
        if (_host is { } host) { host.Suspended = !_surfaceActive || _overlays > 0 || _view is ChainView.List or ChainView.Hidden; }
    }

    /// <summary>Null when the plugin is loaded; otherwise why not ("Loading…" until the engine reports).</summary>
    private string? PluginError(string id) =>
        !_pluginStatus.TryGetValue(id, out var status) ? "Loading…" : status.Loaded ? null : status.Error ?? "Loading…";

    // ---- Rows ------------------------------------------------------------

    private static string EffectName(EffectConfig value) => value.Kind == EffectKind.Plugin ? value.Plugin?.Name ?? "Plugin" : EffectBrowser.Label(value.Kind);

    private string Summary(Model model)
    {
        if (!model.IsPlugin) { return Summary(model.Value); }
        if (_pluginStatus.GetValueOrDefault(model.Value.Plugin!.Id)?.Quarantined == true) { return "Stopped after a crash"; }
        if (PluginError(model.Value.Plugin!.Id) is { } error) { return error.StartsWith("Loading", StringComparison.Ordinal) ? "Loading…" : "Unavailable"; }
        return model.SeparateWindow ? $"{model.Value.Plugin!.Vendor} · own window" : model.Value.Plugin!.Vendor;
    }

    private static string Summary(EffectConfig value) => value.Kind switch
    {
        EffectKind.Gain => $"{value.GainDb:+0.#;-0.#;0} dB",
        EffectKind.HighPass => $"{value.FrequencyHz:0} Hz",
        EffectKind.Equalizer => value.Bands switch
        {
            null => $"{value.FrequencyHz:0} Hz · {value.GainDb:+0.#;-0.#;0} dB",
            { Count: 0 } => "Flat",
            var bands => bands.Count(b => b.Enabled) is var on && on == bands.Count
                ? $"{on} band{(on == 1 ? "" : "s")}" : $"{on} of {bands.Count} bands on"
        },
        EffectKind.Gate => $"Threshold {value.ThresholdDb:0} dB",
        EffectKind.Compressor => $"{value.Ratio:0.#}:1 · {value.ThresholdDb:0} dB",
        _ => $"Ceiling {value.CeilingDb:0.#} dB"
    };

    private void UpdateRowStatus(Model model)
    {
        if (model.Summary is { } summary) { summary.Text = Summary(model); }
        if (model.Status is not { } status || model.Value.Plugin is not { } plugin) { return; }
        var error = PluginError(plugin.Id);
        if (model.Retry is { } retry)
        {
            retry.Visibility = CanRetry(plugin.Id) ? Visibility.Visible : Visibility.Collapsed;
        }
        status.Visibility = error is null || error.StartsWith("Loading", StringComparison.Ordinal) ? Visibility.Collapsed : Visibility.Visible;
        ToolTipService.SetToolTip(status, error);
    }

    private void RenderRows()
    {
        _syncingSelection = true;
        try
        {
            _rows.Clear();
            for (var i = 0; i < _effects.Count; i++) { _rows.Add(Row(_effects[i], i)); }
            _count.Text = _effects.Count == 0 ? string.Empty : $"{_effects.Count}";
            _empty.Visibility = _effects.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
            _list.SelectedItem = _rows.FirstOrDefault(row => ReferenceEquals(row.Tag, _selected));
            UpdateRowActions();
        }
        finally { _syncingSelection = false; }
    }

    private Grid Row(Model model, int index)
    {
        var name = EffectName(model.Value);
        // Sidebar row: icon, name and summary, then the row's actions, the
        // on/off switch and, in the List view, a chevron that opens the editor.
        var row = new Grid { Tag = model, ColumnSpacing = 12, Padding = new(0, _comfortable ? 12 : 8, 0, _comfortable ? 12 : 8), Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent) };
        AutomationProperties.SetName(row, $"Edit {name} {index + 1}");
        row.ColumnDefinitions.Add(new() { Width = new(24) });
        row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });

        var dim = model.Value.Enabled ? 1 : 0.45;
        var icon = EffectBrowser.Icon(model.Value, 18);
        icon.Opacity = dim;
        model.Icon = icon;
        row.Children.Add(icon);

        var text = new StackPanel { VerticalAlignment = VerticalAlignment.Center, Opacity = model.Value.Enabled ? 1 : 0.55 };
        text.Children.Add(TextStyles.Text(name, TextStyles.BodyStrong));
        var summary = TextStyles.Text(Summary(model), TextStyles.SecondaryCaption);
        model.Summary = summary;
        text.Children.Add(summary);
        row.Children.Add(text); Grid.SetColumn(text, 1);

        var status = new FontIcon { Glyph = "\uE7BA", FontSize = 16, Foreground = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 255, 110, 90)), VerticalAlignment = VerticalAlignment.Center, Visibility = Visibility.Collapsed };
        model.Status = status;
        row.Children.Add(status); Grid.SetColumn(status, 2);

        var more = new Button { Content = new FontIcon { Glyph = "\uE712", FontSize = 16 }, Width = 28, Height = 28, Style = TextStyles.Get("QuietButtonStyle"), VerticalAlignment = VerticalAlignment.Center };
        model.More = more;
        ToolTipService.SetToolTip(more, "More");
        row.PointerEntered += (_, _) => { model.Hovered = true; UpdateRowActions(); };
        row.PointerExited += (_, _) => { model.Hovered = false; UpdateRowActions(); };
        more.GotFocus += (_, _) => UpdateRowActions();
        more.LostFocus += (_, _) => UpdateRowActions();

        // A compact switch, like an iOS settings row: on means the effect processes audio.
        var enabled = new ToggleSwitch
        {
            IsOn = model.Value.Enabled, OnContent = null, OffContent = null, MinWidth = 0, Width = 40,
            VerticalAlignment = VerticalAlignment.Center, HorizontalAlignment = HorizontalAlignment.Right,
        };
        AutomationProperties.SetName(enabled, $"Enable {name} {index + 1}");
        ToolTipService.SetToolTip(enabled, "On / off");
        enabled.Toggled += (_, _) => { if (enabled.IsOn != model.Value.Enabled) { UpdateEffect(model, model.Value with { Enabled = enabled.IsOn }); } };
        model.Enabled = enabled;
        row.Children.Add(enabled); Grid.SetColumn(enabled, 4);

        // In the List view (narrow windows) a row opens its editor, as the chevron shows.
        var chevron = new FontIcon
        {
            Glyph = "\uE76C", FontSize = 12, VerticalAlignment = VerticalAlignment.Center, Style = TextStyles.Get("TertiaryIconStyle"),
            Visibility = _view == ChainView.List ? Visibility.Visible : Visibility.Collapsed,
        };
        model.Chevron = chevron;
        row.Children.Add(chevron); Grid.SetColumn(chevron, 5);
        row.Tapped += (_, e) =>
        {
            if (_view != ChainView.List || FromRowControl(e.OriginalSource, row)) { return; }
            _selected = model; _list.SelectedItem = row;
            EditRequested?.Invoke(this, EventArgs.Empty); e.Handled = true;
        };        AutomationProperties.SetName(more, $"Actions for {name} {index + 1}");
        var menu = new MenuFlyout();
        menu.Opening += (_, _) => Overlay(true);
        menu.Closed += (_, _) => Overlay(false);
        void Action(string label, string glyph, Action action, bool available = true)
        {
            var item = new MenuFlyoutItem { Text = label, Icon = new FontIcon { Glyph = glyph }, IsEnabled = available };
            item.Click += (_, _) => action();
            menu.Items.Add(item);
        }
        if (model.IsPlugin)
        {
            var pluginId = model.Value.Plugin!.Id;
            var retry = new MenuFlyoutItem { Text = "Retry", Icon = new FontIcon { Glyph = "" } };
            retry.Click += (_, _) => PluginRetryRequested?.Invoke(this, pluginId);
            model.Retry = retry;
            menu.Items.Add(retry);
            Action("Open in its own window", "", () => OpenSeparately(model), !model.SeparateWindow);
            Action("Show in yap", "", () => ShowInYap(model), model.SeparateWindow);
        }
        else
        {
            Action("Pop out", "", () => PopOut(model), model.Window is null);
            Action("Dock", "", () => Dock(model), model.Window is not null);
        }
        menu.Items.Add(new MenuFlyoutSeparator());
        Action("Move up", "", () => Move(model, -1), index > 0);
        Action("Move down", "", () => Move(model, 1), index < _effects.Count - 1);
        Action("Remove", "", () => Remove(model));
        more.Flyout = menu;
        row.Children.Add(more); Grid.SetColumn(more, 3);
        UpdateRowStatus(model);
        row.DoubleTapped += (_, e) =>
        {
            // A double-click on a row control should only activate that control.
            if (FromRowControl(e.OriginalSource, row)) { return; }
            if (PreferPopOut) { OpenSeparately(model); e.Handled = true; }
        };
        return row;
    }

    // ---- Pane ------------------------------------------------------------

    private void RenderPane()
    {
        _host = null; _parameters = null;
        foreach (var model in _effects) { if (model.Window is null) { model.Editor = null; } }
        RenderPaneHeader();
        if (_selected is not { } selected)
        {
            _paneBody.Content = Placeholder(_effects.Count == 0 ? "Add an effect to start your chain." : "Select an effect to edit it.");
            return;
        }
        if (selected.IsPlugin) { _paneBody.Content = PluginBody(selected); return; }
        if (selected.Window is not null)
        {
            _paneBody.Content = Placeholder($"{EffectName(selected.Value)} is open in its own window.", ("Dock", () => Dock(selected)));
            return;
        }
        var editor = new EffectEditorView(selected.Value, EffectName(selected.Value), value => UpdateEffect(selected, value), _activeSampleRate);
        editor.SetHighContrast(_highContrast);
        selected.Editor = editor;
        _paneBody.Content = PaneScroller(editor, editor.FitHeight);
    }

    private void RenderPaneHeader()
    {
        if (_selected is not { } model) { _paneHeader.Content = null; return; }
        var header = new Grid { ColumnSpacing = 12, MinHeight = 40 };
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        header.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        header.Children.Add(EffectBrowser.Badge(model.Value, 40));
        var titles = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
        titles.Children.Add(TextStyles.Text(EffectName(model.Value), TextStyles.Subtitle));
        var subtitle = model.IsPlugin
            ? $"VST3 plugin · {model.Value.Plugin!.Vendor}" + (_pluginStatus.TryGetValue(model.Value.Plugin.Id, out var s) && s.LatencySamples > 0 && _activeSampleRate is { } rate ? $" · {s.LatencySamples * 1000.0 / rate:0.#} ms latency" : "")
            : $"Built-in effect · {Summary(model.Value)}";
        titles.Children.Add(TextStyles.Text(subtitle, TextStyles.SecondaryCaption));
        header.Children.Add(titles); Grid.SetColumn(titles, 1);
        var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, VerticalAlignment = VerticalAlignment.Center };
        void Act(string text, string glyph, string automation, Action action)
        {
            var content = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
            content.Children.Add(new FontIcon { Glyph = glyph, FontSize = 16 });
            if (_width >= 980) { content.Children.Add(new TextBlock { Text = text }); }
            var button = new Button { Content = content, Height = 32 };
            AutomationProperties.SetName(button, automation);
            ToolTipService.SetToolTip(button, text);
            button.Click += (_, _) => action();
            actions.Children.Add(button);
        }
        if (model.IsPlugin && PluginError(model.Value.Plugin!.Id) is null)
        {
            if (!model.SeparateWindow)
            {
                Act(model.ShowParameters ? "Plugin view" : "Parameters", model.ShowParameters ? "" : "", model.ShowParameters ? "Show plugin view" : "Show parameter list",
                    () => { model.ShowParameters = !model.ShowParameters; RenderPane(); });
                Act("Own window", "", "Open plugin in its own window", () => OpenSeparately(model));
            }
            else { Act("Show in yap", "", "Show plugin in yap", () => ShowInYap(model)); }
        }
        else if (!model.IsPlugin)
        {
            if (model.Window is null) { Act("Pop out", "", "Pop out", () => PopOut(model)); }
            else { Act("Dock", "", "Dock", () => Dock(model)); }
        }
        header.Children.Add(actions); Grid.SetColumn(actions, 2);
        _paneHeader.Content = header;
    }

    private UIElement PluginBody(Model model)
    {
        var plugin = model.Value.Plugin!;
        var status = _pluginStatus.GetValueOrDefault(plugin.Id);
        if (status is { Quarantined: true })
        {
            var message = status.Error ?? $"{plugin.Name} stopped after a crash.";
            return CanRetry(plugin.Id)
                ? Placeholder(message, ("Retry", () => PluginRetryRequested?.Invoke(this, plugin.Id)))
                : Placeholder(message);
        }
        if (PluginError(plugin.Id) is { } error)
        {
            return error.StartsWith("Loading", StringComparison.Ordinal)
                ? Placeholder($"Loading {plugin.Name}… It is checked in a separate process before it runs in your chain.")
                : Placeholder($"{plugin.Name} is unavailable: {error}", ("Remove", () => Remove(model)));
        }
        if (Plugins is not { } bridge) { return Placeholder("Connect to the audio engine to edit this plugin."); }
        if (model.SeparateWindow)
        {
            return Placeholder($"{plugin.Name} is open in its own window.", ("Show in yap", () => ShowInYap(model)));
        }
        if (model.ShowParameters)
        {
            var parameters = new PluginControlsView(plugin, bridge, false, null);
            _parameters = parameters;
            return PaneScroller(parameters, null);
        }
        var host = new PluginEditorHost(plugin, bridge);
        host.Failed += (_, _) =>
        {
            if (!ReferenceEquals(_selected, model)) { return; }
            // A loaded plugin without an embeddable editor: use yap's parameter list.
            if (PluginError(plugin.Id) is null) { model.ShowParameters = true; }
            RenderPane();
        };
        _host = host;
        UpdateSuspension();
        return host;
    }

    private bool CanRetry(string id) =>
        PluginPresentation.CanRetry(_pluginStatus.GetValueOrDefault(id), _supportsPluginRetry);

    /// <summary>
    /// Scrolls pane content. The scroll bar sits in the card's right padding,
    /// so content keeps the same right edge as the header's buttons.
    /// </summary>
    private static ScrollViewer PaneScroller(UIElement content, Action<double>? viewportHeight)
    {
        var scroller = new ScrollViewer
        {
            Content = content, HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled, VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
            Margin = new(0, 0, -16, 0), Padding = new(0, 0, 16, 0),
        };
        if (viewportHeight is not null) { scroller.SizeChanged += (_, e) => viewportHeight(e.NewSize.Height); }
        return scroller;
    }

    private static StackPanel Placeholder(string text, params (string Label, Action Action)[] actions)
    {
        var panel = new StackPanel { Spacing = 12, VerticalAlignment = VerticalAlignment.Center, HorizontalAlignment = HorizontalAlignment.Center, MaxWidth = 420 };
        var message = TextStyles.Text(text, TextStyles.SecondaryBody, wrap: true);
        message.TextAlignment = TextAlignment.Center;
        panel.Children.Add(message);
        foreach (var (label, action) in actions)
        {
            var button = new Button { Content = label, HorizontalAlignment = HorizontalAlignment.Center };
            button.Click += (_, _) => action();
            panel.Children.Add(button);
        }
        return panel;
    }

    // ---- Separate windows ---------------------------------------------------

    private async void OpenSeparately(Model model)
    {
        if (!model.IsPlugin) { PopOut(model); return; }
        var plugin = model.Value.Plugin!;
        if (Plugins is not { } bridge) { Message?.Invoke(this, "Connect to the audio engine to open the plugin window."); return; }
        try
        {
            if (ReferenceEquals(model, _selected)) { _paneBody.Content = Placeholder($"Opening {plugin.Name}…"); _host = null; }
            await bridge.OpenEditorAsync(plugin.Id);
            model.SeparateWindow = true;
            UpdateRowStatus(model);
            RenderRows();
            if (ReferenceEquals(model, _selected)) { RenderPane(); }
        }
        catch (Exception error) when (error is EngineException or IOException) { Message?.Invoke(this, $"{plugin.Name}: {error.Message}"); RenderPane(); }
    }

    private async void ShowInYap(Model model)
    {
        if (model.Value.Plugin is not { } plugin || Plugins is not { } bridge) { return; }
        try { await bridge.CloseEditorAsync(plugin.Id); }
        catch (Exception error) when (error is EngineException or IOException) { }
        model.SeparateWindow = false;
        _selected = model;
        UpdateRowStatus(model);
        RenderRows(); RenderPane();
    }

    private void PopOut(Model model)
    {
        if (model.Window is { } existing) { existing.Activate(); return; }
        var window = new Window { Title = $"yap · {EffectName(model.Value)}" };
        model.Closing = false;
        window.AppWindow.Closing += (_, _) => model.Closing = true;
        var panel = new StackPanel { Padding = new(16), Spacing = 16 };
        var heading = new Grid { ColumnSpacing = 12 };
        heading.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        heading.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        heading.Children.Add(EffectBrowser.Badge(model.Value, 40));
        var name = TextStyles.Text(EffectName(model.Value), TextStyles.Subtitle);
        name.VerticalAlignment = VerticalAlignment.Center;
        heading.Children.Add(name); Grid.SetColumn(name, 1);
        panel.Children.Add(heading);
        var editor = new EffectEditorView(model.Value, EffectName(model.Value), value => UpdateEffect(model, value), _activeSampleRate);
        editor.SetHighContrast(_highContrast);
        model.Editor = editor;
        panel.Children.Add(editor);
        var dock = new Button { Content = "Dock" }; dock.Click += (_, _) => Dock(model); panel.Children.Add(dock);
        var editorRoot = new ScrollViewer
        {
            Content = panel, HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled, RequestedTheme = ActualTheme,
            Background = new SolidColorBrush(ActualTheme == ElementTheme.Dark ? Windows.UI.Color.FromArgb(255, 25, 27, 25) : Windows.UI.Color.FromArgb(255, 247, 247, 242)),
        };
        var windowRoot = new Grid { RequestedTheme = ActualTheme };
        windowRoot.RowDefinitions.Add(new() { Height = GridLength.Auto });
        windowRoot.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        var titleBar = new TitleBar { Title = window.Title, IconSource = new ImageIconSource { ImageSource = new Microsoft.UI.Xaml.Media.Imaging.BitmapImage(new Uri("ms-appx:///Assets/yap-icon.png")) } };
        AutomationProperties.SetAutomationId(titleBar, "EffectTitleBar");
        windowRoot.Children.Add(titleBar);
        windowRoot.Children.Add(editorRoot); Grid.SetRow(editorRoot, 1);
        editorRoot.Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent);
        window.Content = windowRoot;
        window.ExtendsContentIntoTitleBar = true;
        window.SetTitleBar(titleBar);
        model.Appearance = new WindowAppearance(window);
        model.Appearance.Apply(windowRoot, _preferences, ActualTheme == ElementTheme.Light, _highContrast, _contrastBackground);
        windowRoot.Loaded += (_, _) =>
        {
            void Adapt()
            {
                if (windowRoot.XamlRoot is not { } xr) { return; }
                windowRoot.HorizontalAlignment = HorizontalAlignment.Left; windowRoot.VerticalAlignment = VerticalAlignment.Top;
                windowRoot.Width = xr.Size.Width / InterfaceScale; windowRoot.Height = xr.Size.Height / InterfaceScale;
                windowRoot.RenderTransform = new ScaleTransform { ScaleX = InterfaceScale, ScaleY = InterfaceScale };
            }
            model.Reflow = Adapt; windowRoot.XamlRoot.Changed += (_, _) => Adapt(); Adapt();
        };
        window.AppWindow.Resize(new SizeInt32(520, 640));
        window.AppWindow.SetIcon(Path.Combine(AppContext.BaseDirectory, "Assets", "icon.ico"));
        model.Window = window;
        window.Closed += (_, _) =>
        {
            model.Appearance?.Close(); model.Appearance = null; model.Window = null; model.Reflow = null; model.Editor = null;
            DispatcherQueue.TryEnqueue(() => { if (IsLoaded) { RenderRows(); if (ReferenceEquals(model, _selected)) { RenderPane(); } } });
        };
        RenderRows(); if (ReferenceEquals(model, _selected)) { RenderPane(); }
        window.Activate();
    }

    private void Dock(Model model)
    {
        _selected = model;
        if (model.Window is { } window) { model.Closing = true; window.Close(); }
        else { RenderRows(); RenderPane(); }
    }

    /// <summary>A thin divider that resizes the effect list by dragging or arrow keys.</summary>
    private sealed partial class Splitter : Grid
    {
        private double? _start;
        private double _moved;
        public event EventHandler<double>? Dragged;
        public event EventHandler? Finished;

        public Splitter()
        {
            Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent);
            IsTabStop = true; UseSystemFocusVisuals = true;
            AutomationProperties.SetName(this, "Resize effect list");
            ToolTipService.SetToolTip(this, "Drag to resize");
            // A short grip, not a full-height line: the gap between the two cards
            // is the divider, and the grip only shows that it can be dragged.
            var line = new Border { Width = 4, Height = 32, CornerRadius = new(2), HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center, Opacity = 0, Background = new SolidColorBrush(Microsoft.UI.Colors.Gray) };
            Children.Add(line);
            ProtectedCursor = InputSystemCursor.Create(InputSystemCursorShape.SizeWestEast);
            var hovered = false;
            void UpdateGrip() => line.Opacity = hovered || _start is not null || FocusState != FocusState.Unfocused ? 0.7 : 0;
            PointerEntered += (_, _) => { hovered = true; UpdateGrip(); };
            PointerExited += (_, _) => { hovered = false; UpdateGrip(); };
            GotFocus += (_, _) => UpdateGrip();
            LostFocus += (_, _) => UpdateGrip();
            PointerPressed += (_, e) => { _start = e.GetCurrentPoint(null).Position.X; _moved = 0; CapturePointer(e.Pointer); UpdateGrip(); e.Handled = true; };
            PointerMoved += (_, e) =>
            {
                if (_start is not { } start) { return; }
                var x = e.GetCurrentPoint(null).Position.X - start;
                Dragged?.Invoke(this, x - _moved); _moved = x;
            };
            PointerReleased += (_, e) => { if (_start is null) { return; } _start = null; ReleasePointerCapture(e.Pointer); UpdateGrip(); Finished?.Invoke(this, EventArgs.Empty); };
            PointerCaptureLost += (_, _) => { if (_start is not null) { _start = null; UpdateGrip(); Finished?.Invoke(this, EventArgs.Empty); } };
            KeyDown += (_, e) =>
            {
                var step = e.Key switch { Windows.System.VirtualKey.Left => -24, Windows.System.VirtualKey.Right => 24, _ => 0 };
                if (step == 0) { return; }
                Dragged?.Invoke(this, step); Finished?.Invoke(this, EventArgs.Empty); e.Handled = true;
            };
        }
    }
}
