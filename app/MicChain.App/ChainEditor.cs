using System.Collections.ObjectModel;
using MicChain.EngineClient;
using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Windows.Graphics;

namespace MicChain.App;

/// <summary>What the chain editor shows: list and editor side by side, one of them, or neither (another view covers the area).</summary>
public enum ChainView { Split, List, Editor, Hidden }

/// <summary>
/// Which chain an editor edits: the mic's (any effect or plugin), what you hear, or a channel's
/// (built-in effects only). Noise suppression is offered for a voice: the mic and the second input.
/// </summary>
internal enum ChainTarget { Mic, Hear, Channel, Voice }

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
        /// <summary>The row in the list, kept between renders so only what changed animates.</summary>
        public Grid? Row;
        public Window? Window;
        public Action? Reflow;
        public WindowAppearance? Appearance;
        public bool Closing;
        public EffectEditorView? Editor;
        public ToggleSwitch? Enabled;
        public TextBlock? Summary;
        public FontIcon? Status;
        /// <summary>"+N ms" when the effect delays the audio by more than about 2 ms.</summary>
        public TextBlock? Delay;
        public Button? More;
        public FrameworkElement? Icon;
        public FontIcon? Chevron;
        public bool Hovered;
        /// <summary>The thin bar under the summary that shows how much of the effect is heard.</summary>
        public Grid? Amount;
        public ColumnDefinition? AmountFill, AmountRest;
        /// <summary>The wheel or keyboard just changed the amount: the summary shows it for a moment.</summary>
        public bool Adjusting;
        /// <summary>Wheel travel short of a whole step (precision touchpads send small deltas).</summary>
        public double WheelRemainder;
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
    private TextBlock? _paneSubtitle;
    private readonly ContentControl _paneBody = new() { HorizontalContentAlignment = HorizontalAlignment.Stretch, VerticalContentAlignment = VerticalAlignment.Stretch };
    private readonly ToggleButton _bypass = new()
    {
        Content = new FontIcon { Glyph = "\uE7E8", FontSize = 16 }, Width = 32, Height = 32, Padding = new(0), CornerRadius = new(8),
        Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent), BorderThickness = new(0),
    };
    private readonly TextBlock _pluginLatency = TextStyles.Text("", TextStyles.SecondaryCaption);
    private readonly StackPanel _empty = new() { Spacing = 4, Margin = new(0, 16, 0, 0), Visibility = Visibility.Collapsed };
    private readonly Button _add = new() { Width = 32, Height = 32 };
    private readonly EffectBrowser _browser;
    private readonly UserControl _editors = new() { HorizontalContentAlignment = HorizontalAlignment.Stretch, VerticalContentAlignment = VerticalAlignment.Stretch };
    private readonly Border _browserPanel = TextStyles.Card();
    private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromMilliseconds(180) };
    private readonly DispatcherTimer _analysisTimer = new() { Interval = TimeSpan.FromMilliseconds(33) };
    /// <summary>How long a row shows its amount after the last wheel step or key press.</summary>
    private readonly DispatcherTimer _amountTimer = new() { Interval = TimeSpan.FromMilliseconds(1200) };
    private Model? _adjusting;
    private readonly AnalysisSnapshot _analysis = new();
    private Func<AnalysisSnapshot, bool>? _readAnalysis;
    private ulong _lastAnalysisSequence;
    private bool _lastAnalysisLive;
    private PluginEditorHost? _host;
    private PluginControlsView? _parameters;
    private Dictionary<string, PluginStatus> _pluginStatus = [];
    /// <summary>The rate the engine's plugin latencies are counted at.</summary>
    private double? _statusRate;
    /// <summary>Parameters of the plugin the low-latency hint was looked up for; null while loading or unknown.</summary>
    private string? _hintPluginId;
    private List<PluginParameter>? _hintParameters;
    private bool _supportsPluginRetry;
    private Model? _selected;
    /// <summary>The effect the pane last showed: a different one comes in with a short entrance.</summary>
    private Model? _paneModel;
    private bool _browserOpen;
    private bool _showing, _surfaceActive = true, _syncingSelection;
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
    /// <summary>A docked plugin needs this many more physical pixels to show at its own size.</summary>
    public event EventHandler<(int Width, int Height)>? RoomNeeded;
    public event EventHandler? BrowserVisibilityChanged;
    /// <summary>Add effect is open (it may still be fading out for a moment after it closes).</summary>
    public bool IsBrowserOpen => _browserOpen;

    /// <summary>Split shows list and editor side by side; List and Editor show one of them (narrow windows).</summary>
    public ChainView View
    {
        get => _view;
        set
        {
            if (_view == value) { return; }
            var previous = _view;
            _view = value; ApplyLayout();
            // Narrow windows: the editor slides in from the side it opens towards,
            // and the list from the other. 12 px stays inside the window's gutter.
            if (previous == ChainView.List && value == ChainView.Editor) { Motion.Enter(_pane, dx: 12, dy: 0); }
            else if (previous == ChainView.Editor && value == ChainView.List) { Motion.Enter(_listCard, dx: -12, dy: 0); }
            // Rows stay as they are (rebuilding them would drop their automation peers); only the chevron changes.
            foreach (var model in _effects) { if (model.Chevron is { } chevron) { chevron.Visibility = value == ChainView.List ? Visibility.Visible : Visibility.Collapsed; } }
        }
    }

    /// <summary>Engine access for plugin effects; null while disconnected.</summary>
    public IPluginBridge? Plugins { get; set; }
    /// <summary>Whether the entire effect chain is currently bypassed.</summary>
    internal bool VoiceChain => _voiceChain;

    public bool ChainBypassed
    {
        get => _bypass.IsChecked == true;
        set { if (_bypass.IsChecked != value) { _bypass.IsChecked = value; } }
    }
    /// <summary>Reads the latest live spectrum and stage meters; null while disconnected.</summary>
    public Func<AnalysisSnapshot, bool>? ReadAnalysis
    {
        get => _readAnalysis;
        set
        {
            _readAnalysis = value;
            if (value is null) { ClearAnalysis(); }
            UpdateAnalysisPolling();
        }
    }
    public bool PreferPopOut { get; set; }
    public double InterfaceScale { get; private set; } = 1;

    public IReadOnlyList<PluginCatalogEntry> AvailablePlugins
    {
        get => _catalog;
        set { _catalog = value; _browser.SetPlugins(value); }
    }

    /// <summary>What the connected engine can run, so Add effect offers only what works.</summary>
    public void SetEngineCapabilities(IReadOnlyCollection<string>? capabilities)
    {
        // Inline and High quality noise suppression's delay is counted for the mic only, so only the mic chain offers them.
        _capabilities = _inlineChain ? capabilities
            : capabilities?.Where(c => c is not (NoiseGuide.InlineCapability or NoiseGuide.HighQualityCapability)).ToArray();
        _browser.SetCapabilities(capabilities);
        RefreshVoiceChecks();
    }

    /// <summary>
    /// What the connected engine can run; the noise suppression editor offers inline mode only where it works,
    /// and gate editors offer "Voice only" only where the engine has it.
    /// </summary>
    private IReadOnlyCollection<string>? _capabilities;
    /// <summary>The mic chain: inline noise suppression's delay is reported for it.</summary>
    private readonly bool _inlineChain;
    /// <summary>The mic and voice-channel chains offer a gate that opens only for a voice.</summary>
    private readonly bool _voiceChain;

    /// <summary>
    /// Tells each open gate editor whether it offers "Voice only" and where its
    /// voice check comes from, which changes as effects move or switch.
    /// </summary>
    private void RefreshVoiceChecks()
    {
        var chain = _effects.Select(model => model.Value).ToList();
        for (var index = 0; index < _effects.Count; index++)
        {
            if (_effects[index] is { Editor: { } editor, Value.Kind: EffectKind.Gate } model)
            {
                editor.SetVoiceCheck(GateGuide.Offered(_voiceChain, _capabilities, model.Value), GateGuide.CheckFor(chain, index));
            }
        }
    }

    /// <summary>Plugin files that changed since the last scan, offered for a scan in Add effect.</summary>
    public void SetPendingPluginFiles(int count) => _browser.SetPendingScan(count);

    public double? ActiveSampleRate
    {
        get => _activeSampleRate;
        set
        {
            if (_activeSampleRate == value) { return; }
            _activeSampleRate = value;
            if (value is null) { ClearAnalysis(); }
            foreach (var model in _effects) { model.Editor?.SetSampleRate(value); }
            UpdateAnalysisPolling();
        }
    }

    /// <summary>False while Settings covers the mixer; embedded editors hide.</summary>
    public bool IsSurfaceActive
    {
        get => _surfaceActive;
        set
        {
            if (_surfaceActive == value) { return; }
            _surfaceActive = value;
            if (!value) { CloseBrowser(restoreFocus: false); }
            UpdateSuspension();
        }
    }

    /// <summary>Available width in logical pixels; bounds the list width and labels the pane's buttons.</summary>
    public double LogicalWidth
    {
        get => _width;
        set
        {
            if (Math.Abs(_width - value) <= 1) { return; }
            // The header's buttons gain their labels at 980 px; rebuild it only
            // when that changes, not on every step of a window resize.
            var labelled = LabelledActions;
            _width = value;
            ApplyLayout();
            if (LabelledActions != labelled) { RenderPaneHeader(); }
        }
    }
    private bool LabelledActions => _width >= 980;

    /// <summary>
    /// The preset slot below the overview and chain controls.
    /// Shows only while the list is a sidebar (Split view).
    /// </summary>
    public StackPanel SidebarPresets { get; } = new() { Spacing = 6 };
    /// <summary>
    /// The bottom of the sidebar, under a hairline: the window puts input and
    /// output here. It shows only while the list is a sidebar (Split view).
    /// </summary>
    public Grid SidebarFooter { get; } = new();
    internal FrameworkElement? Overview { get; set; }

    internal void SetOverviewButton(Button button)
    {
        button.FontSize = 13;
        button.Padding = new(8, 4, 8, 4);
        button.Click += (_, _) => ShowOverview();
        TitleSlot.Content = button;
    }

    internal Action<AnalysisSnapshot?>? OverviewSignal { get; set; }
    private readonly TextBlock _bypassNote = TextStyles.Text("Effects bypassed · Audio passes through unchanged", TextStyles.Caption, wrap: true);

    internal bool HasEmbeddedEditor => _host is not null;

    internal void ShowOverview()
    {
        if (Overview is null) { return; }
        CloseBrowser(restoreFocus: false);
        _selected = null;
        RenderRows();
        RenderPane();
        if (_view == ChainView.List) { EditRequested?.Invoke(this, EventArgs.Empty); }
    }
    /// <summary>The overview action or the channel editor’s back button.</summary>
    public ContentControl TitleSlot { get; } = new();
    private readonly Border _sidebarFooter = new();

    public double ListWidth
    {
        get => _listWidth;
        set { _listWidth = Math.Max(MinListWidth, value); ApplyLayout(); }
    }

    public ChainEditor() : this(ChainTarget.Mic) { }

    /// <summary>
    /// The pane's subtitle for a built-in effect. On the headphone chain it
    /// names the chain, so the narrow Editor view (which hides the list and
    /// its heading) still says which chain is being edited.
    /// </summary>
    private readonly string _builtInLabel;
    /// <summary>The headphone chain's status card sits in the sidebar slot and stays in the narrow List view.</summary>
    private readonly bool _slotInList;

    internal ChainEditor(bool headphones) : this(headphones ? ChainTarget.Hear : ChainTarget.Mic) { }

    internal ChainEditor(ChainTarget target)
    {
        _builtInLabel = target switch
        {
            ChainTarget.Hear => "Effects on what you hear",
            ChainTarget.Channel or ChainTarget.Voice => "Channel chain",
            _ => "Built-in effect",
        };
        _slotInList = target != ChainTarget.Mic;
        _inlineChain = target == ChainTarget.Mic;
        _voiceChain = target is ChainTarget.Mic or ChainTarget.Voice;
        _browser = new EffectBrowser(builtInsOnly: target != ChainTarget.Mic, noiseSuppression: target is ChainTarget.Mic or ChainTarget.Voice);
        HorizontalContentAlignment = HorizontalAlignment.Stretch; VerticalContentAlignment = VerticalAlignment.Stretch;
        BuildListPanel(target);
        BuildPane();
        _splitter.Dragged += (_, delta) => { ListWidth = _listWidth + delta; };
        _splitter.Finished += (_, _) => ListWidthChanged?.Invoke(this, _listWidth);
        _listCard.Child = _listPanel;
        _root.Children.Add(_listCard); _root.Children.Add(_splitter); _root.Children.Add(_pane);
        _editors.Content = _root;
        _browserPanel.Child = _browser;
        _browserPanel.Visibility = Visibility.Collapsed;
        Content = new Grid { Children = { _editors, _browserPanel } };
        _timer.Tick += (_, _) => { _timer.Stop(); EditDebounced?.Invoke(this, EventArgs.Empty); };
        _analysisTimer.Tick += (_, _) => PollAnalysis();
        _amountTimer.Tick += (_, _) => EndAdjusting();
        Unloaded += (_, _) => _analysisTimer.Stop();
        Loaded += (_, _) => UpdateAnalysisPolling();
        ApplyLayout(); RenderRows(); RenderPane();
    }

    private void BuildListPanel(ChainTarget target)
    {
        _listPanel.RowDefinitions.Add(new() { Height = GridLength.Auto });
        _listPanel.RowDefinitions.Add(new() { Height = GridLength.Auto });
        _listPanel.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        // Same 40 px header height as the editor pane, so both titles line up.
        var header = new Grid { ColumnSpacing = 8, MinHeight = 40 };
        header.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        TitleSlot.VerticalAlignment = VerticalAlignment.Center;
        TitleSlot.IsTabStop = false;
        header.Children.Add(TitleSlot);
        AutomationProperties.SetAutomationId(_bypass, "ChainBypass");
        AutomationProperties.SetName(_bypass, "Bypass chain");
        ToolTipService.SetToolTip(_bypass, "Compare without effects. Bypass keeps audio playing.");
        _bypassNote.Visibility = Visibility.Collapsed;
        if (target != ChainTarget.Mic) { SidebarPresets.Children.Add(_bypassNote); }
        _bypass.Checked += (_, _) => { _bypassNote.Visibility = Visibility.Visible; EditChanged(); UpdateDelays(); };
        _bypass.Unchecked += (_, _) => { _bypassNote.Visibility = Visibility.Collapsed; EditChanged(); UpdateDelays(); };
        header.Children.Add(_bypass); Grid.SetColumn(_bypass, 1);
        var plus = new FontIcon { Glyph = "\uE710", FontSize = 16, Style = TextStyles.Get("EffectIconStyle") };
        var addLabel = new TextBlock { Text = "Add effect", VerticalAlignment = VerticalAlignment.Center, Visibility = Visibility.Collapsed };
        _add.Content = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6, Children = { plus, addLabel } };
        bool? labelled = null;
        header.SizeChanged += (_, e) =>
        {
            var fits = e.NewSize.Width >= 300;
            if (labelled == fits) { return; }
            labelled = fits;
            addLabel.Visibility = fits ? Visibility.Visible : Visibility.Collapsed;
            _add.Width = fits ? double.NaN : 32;
            _add.Padding = fits ? new(8, 0, 8, 0) : new(0);
        };
        _add.Style = TextStyles.Get("QuietButtonStyle");
        ToolTipService.SetToolTip(_add, target switch
        {
            ChainTarget.Hear => "Add an effect to what you hear",
            ChainTarget.Channel or ChainTarget.Voice => "Add an effect to this channel",
            _ => "Add an effect or plugin",
        });
        AutomationProperties.SetAutomationId(_add, "AddEffect");
        AutomationProperties.SetName(_add, "Add effect");
        _add.Click += (_, _) => OpenBrowser();
        header.Children.Add(_add); Grid.SetColumn(_add, 2);
        AutomationProperties.SetAutomationId(_pluginLatency, "PluginChainLatency");
        ToolTipService.SetToolTip(_pluginLatency, "Delay the effects add: inline or High quality noise suppression and what the active plugins report");
        _pluginLatency.Visibility = Visibility.Collapsed;
        var heading = new StackPanel { Children = { header, _pluginLatency } };
        _listPanel.Children.Add(heading);
        SidebarPresets.Margin = new(0, 0, 0, 4);
        if (target == ChainTarget.Mic)
        {
            _listPanel.Children.Add(SidebarPresets);
            Grid.SetRow(SidebarPresets, 1);
        }
        _browser.Chosen += (_, value) => { CloseBrowser(); AddEffect(value); };
        _browser.ScanRequested += (_, _) => { CloseBrowser(restoreFocus: false); ScanRequested?.Invoke(this, EventArgs.Empty); };
        _browser.Dismissed += (_, _) => CloseBrowser();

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
            RenderPane();
        };
        _list.KeyDown += (_, e) =>
        {
            // Plus and minus change the selected effect's amount, like the wheel over its row.
            if (AmountKeyStep(e.Key) is { } direction && _selected is { } focused && !FromRowControl(e.OriginalSource, _list))
            {
                StepAmount(focused, direction, Fine());
                e.Handled = true;
                return;
            }
            // Buttons and switches in a row retain their own Enter behavior.
            if (e.Key != Windows.System.VirtualKey.Enter || _selected is not { } model || FromRowControl(e.OriginalSource, _list)) { return; }
            if (_view == ChainView.List) { EditRequested?.Invoke(this, EventArgs.Empty); e.Handled = true; }
            else if (PreferPopOut) { OpenSeparately(model); e.Handled = true; }
        };
        _list.DragItemsCompleted += (_, _) => AdoptRowOrder();
        // Screen readers and UI Automation read the item container, not the panel inside it.
        _list.ContainerContentChanging += (_, e) =>
        {
            if (e.Item is not Grid row) { return; }
            AutomationProperties.SetName(e.ItemContainer, AutomationProperties.GetName(row));
            AutomationProperties.SetHelpText(e.ItemContainer, AmountHelp);
        };
        var listArea = new Grid();
        listArea.Children.Add(_list);
        _empty.Children.Add(TextStyles.Text(target switch
        {
            ChainTarget.Hear => "Add Parametric EQ to shape what you hear.",
            ChainTarget.Channel or ChainTarget.Voice => "Add an effect to shape this channel.",
            _ => "How do you want to sound?",
        }, TextStyles.BodyStrong, wrap: true));
        _empty.Children.Add(TextStyles.Text(target == ChainTarget.Mic ? "Try a preset or add an effect with +." : "Add an effect with +. Drag effects to reorder them.", TextStyles.SecondaryBody, wrap: true));
        // The headphone setup card and channel help scroll with the effects.
        if (target != ChainTarget.Mic)
        {
            _list.Header = new StackPanel { Margin = new(8, 0, 8, 0), Spacing = 8, Children = { SidebarPresets, _empty } };
            Grid.SetRow(listArea, 1);
            Grid.SetRowSpan(listArea, 2);
        }
        else
        {
            Grid.SetRow(listArea, 2);
            _empty.Margin = new(0, 4, 0, 0);
            _list.Header = new StackPanel { Margin = new(8, 0, 8, 6), Spacing = 6, Children = { _bypassNote, _empty } };
        }
        _listPanel.Children.Add(listArea);
        _listPanel.RowDefinitions.Add(new() { Height = GridLength.Auto });
        _sidebarFooter.Style = TextStyles.Get("SidebarFooterStyle");
        _sidebarFooter.Margin = new(0, 4, 0, 0);
        _sidebarFooter.Child = SidebarFooter;
        _listPanel.Children.Add(_sidebarFooter); Grid.SetRow(_sidebarFooter, 3);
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
        using var timing = ResizeProbe.Time("ChainEditor.ApplyLayout");
        if (_view is ChainView.Editor or ChainView.Hidden) { CloseBrowser(restoreFocus: false); }
        // Column widths change in place: replacing the definitions on every
        // resize step made the whole area measure from scratch each time.
        if (_view == ChainView.Split)
        {
            var max = Math.Max(MinListWidth, _width * 0.55);
            _listWidth = Math.Clamp(_listWidth, MinListWidth, max);
            SetColumns(new GridLength(_listWidth), new GridLength(16), new GridLength(1, GridUnitType.Star));
            SetColumn(_listCard, 0); SetColumn(_splitter, 1); SetColumn(_pane, 2);
        }
        else
        {
            // One view fills the area; the window's segmented control switches.
            SetColumns(new GridLength(1, GridUnitType.Star));
            SetColumn(_listCard, 0); SetColumn(_splitter, 0); SetColumn(_pane, 0);
        }
        var split = _view == ChainView.Split;
        var padding = new Thickness(0, split ? 12 : 0, 0, 0);
        if (!_listCard.Padding.Equals(padding)) { _listCard.Padding = padding; }
        SetVisible(_listCard, _view is ChainView.Split or ChainView.List);
        SetVisible(_pane, _view is ChainView.Split or ChainView.Editor);
        SetVisible(_splitter, split);
        SetVisible(SidebarPresets, split || ((_slotInList || OverviewSignal is not null) && _view == ChainView.List));
        // Input and output moved to the window's footer; the sidebar's footer
        // shows only if something is placed in it.
        SetVisible(_sidebarFooter, split && SidebarFooter.Children.Count > 0);
        UpdateSuspension();
    }

    private void SetColumns(params GridLength[] widths)
    {
        var columns = _root.ColumnDefinitions;
        if (_root.RowDefinitions.Count > 0) { _root.RowDefinitions.Clear(); }
        while (columns.Count > widths.Length) { columns.RemoveAt(columns.Count - 1); }
        for (var i = 0; i < widths.Length; i++)
        {
            if (i == columns.Count) { columns.Add(new() { Width = widths[i] }); }
            else if (!columns[i].Width.Equals(widths[i])) { columns[i].Width = widths[i]; }
        }
    }

    private static void SetColumn(FrameworkElement element, int column) { if (Grid.GetColumn(element) != column) { Grid.SetColumn(element, column); } }

    private static void SetVisible(UIElement element, bool visible)
    {
        var visibility = visible ? Visibility.Visible : Visibility.Collapsed;
        if (element.Visibility != visibility) { element.Visibility = visibility; }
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
            RenderRows(replace: true); RenderPane();
        }
        finally { _showing = false; }
    }

    public void CloseEditors()
    {
        _analysisTimer.Stop();
        foreach (var model in _effects.ToArray())
        {
            model.Closing = true; model.Window?.Close();
            if (model.SeparateWindow && model.Value.Plugin is { } plugin) { _ = Plugins?.CloseEditorAsync(plugin.Id); }
        }
        _paneBody.Content = null; _host = null; _parameters = null;
    }

    private void EditChanged()
    {
        RefreshVoiceChecks();
        if (_showing) { return; }
        DraftEdited?.Invoke(this, new(_bypass.IsChecked == true, _effects.Select(e => e.Value).ToArray()));
        _timer.Stop(); _timer.Start();
    }

    /// <summary>
    /// Adds an effect and selects it: at the end of the chain, or for noise
    /// suppression where <see cref="EffectPlacement"/> says it works best.
    /// </summary>
    public void Add(EffectConfig value) => AddEffect(value);

    /// <summary>The chain's effects in order, as the draft holds them.</summary>
    public IReadOnlyList<EffectConfig> Effects => _effects.Select(model => model.Value).ToList();

    /// <summary>Turns every effect of <paramref name="kind"/> on or off, as its switch would.</summary>
    public void SetEnabled(EffectKind kind, bool enabled)
    {
        foreach (var model in _effects.Where(m => m.Value.Kind == kind).ToList())
        {
            UpdateEffect(model, model.Value with { Enabled = enabled });
        }
    }

    /// <summary>The chain's effects in order, as search finds them.</summary>
    public IReadOnlyList<(string Name, string Summary, string Glyph)> EffectList =>
        _effects.Select(model => (EffectName(model.Value), Summary(model), EffectBrowser.Glyph(model.Value))).ToList();

    /// <summary>Selects the effect at <paramref name="index"/> and shows its editor.</summary>
    public void SelectEffect(int index)
    {
        if (index < 0 || index >= _effects.Count) { return; }
        CloseBrowser(restoreFocus: false);
        _selected = _effects[index];
        RenderRows(); RenderPane();
        if (_view == ChainView.List) { EditRequested?.Invoke(this, EventArgs.Empty); }
    }

    private void AddEffect(EffectConfig value)
    {
        if (_effects.Count >= 16) { Message?.Invoke(this, "A chain holds at most 16 effects."); return; }
        var model = new Model { Value = value };
        var index = EffectPlacement.InsertIndex(_effects.Select(e => e.Value.Kind).ToArray(), value.Kind);
        _effects.Insert(index, model); _selected = model; RenderRows(); RenderPane(); EditChanged();
        // Not at the end, where the user would look for it: say where it went.
        if (index < _effects.Count - 1)
        {
            var after = index > 0 ? $"after {EffectName(_effects[index - 1].Value)} and " : string.Empty;
            Message?.Invoke(this, $"{EffectName(value)} added {after}before {EffectName(_effects[index + 1].Value)}, where it works best. You can move it.");
        }
    }

    private void Remove(Model model)
    {
        var index = _effects.IndexOf(model);
        _effects.Remove(model); model.Closing = true; model.Window?.Close();
        if (model.SeparateWindow && model.Value.Plugin is { } plugin) { _ = Plugins?.CloseEditorAsync(plugin.Id); }
        if (ReferenceEquals(_selected, model)) { _selected = _effects.Count == 0 ? null : _effects[Math.Clamp(index, 0, _effects.Count - 1)]; }
        // The row's focus went with it: hand it to the row that takes its place.
        var hadFocus = model.Row is { } row && HasFocusWithin(row);
        RenderRows(); RenderPane(); EditChanged();
        if (hadFocus)
        {
            DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
            {
                if (_selected?.Row is { } next && _list.ContainerFromItem(next) is Control container) { container.Focus(FocusState.Programmatic); }
                else { _add.Focus(FocusState.Programmatic); }
            });
        }
    }

    private bool HasFocusWithin(DependencyObject root)
    {
        if (XamlRoot is null) { return false; }
        for (var element = FocusManager.GetFocusedElement(XamlRoot) as DependencyObject; element is not null; element = VisualTreeHelper.GetParent(element))
        {
            if (element == root || (element is ContentControl item && ReferenceEquals(item.Content, root))) { return true; }
        }
        return false;
    }

    private void Move(Model model, int step)
    {
        var index = _effects.IndexOf(model); var next = index + step;
        if (next < 0 || next >= _effects.Count) { return; }
        // The neighbour is redrawn on the other side of the moved row, which keeps
        // its container (and keyboard focus). The list's add and delete
        // transitions would play one after the other, so the swap happens with
        // them off and both rows then slide from where they were.
        var neighbour = _effects[next];
        var movedFrom = RowTop(model.Row); var neighbourFrom = RowTop(neighbour.Row);
        neighbour.Row = null;
        _effects.RemoveAt(index); _effects.Insert(next, model);
        var transitions = _list.ItemContainerTransitions;
        _list.ItemContainerTransitions = new Microsoft.UI.Xaml.Media.Animation.TransitionCollection();
        RenderRows();
        _list.UpdateLayout();
        _list.ItemContainerTransitions = transitions;
        SlideRow(model.Row, movedFrom); SlideRow(neighbour.Row, neighbourFrom);
        EditChanged();
    }

    /// <summary>Where a row's container sits in the list, or null when it has none.</summary>
    private double? RowTop(Grid? row) =>
        row is not null && _list.ContainerFromItem(row) is UIElement container ? container.TransformToVisual(_list).TransformPoint(default).Y : null;

    private void SlideRow(Grid? row, double? from)
    {
        if (from is not { } start || RowTop(row) is not { } end || _list.ContainerFromItem(row) is not UIElement container) { return; }
        Motion.SlideFrom(container, (float)(start - end));
    }

    /// <summary>After a drag, the list's order becomes the chain's order.</summary>
    private void AdoptRowOrder()
    {
        var order = _rows.Select(row => (Model)row.Tag).ToList();
        if (order.SequenceEqual(_effects)) { return; }
        _effects.Clear(); _effects.AddRange(order);
        // The rows are already where the drag left them; this only renumbers them.
        RenderRows(); EditChanged();
    }

    private void UpdateEffect(Model model, EffectConfig value)
    {
        // A popped-out editor of a replaced chain can still report a value while it closes.
        if (model.Value == value || !_effects.Contains(model)) { return; }
        model.Value = value;
        if (model.Enabled is { } enabled && enabled.IsOn != value.Enabled) { enabled.IsOn = value.Enabled; }
        if (model.Summary is { } summary)
        {
            var summaryText = RowSummary(model);
            if (summary.Text != summaryText) { summary.Text = summaryText; }
            if (summary.Parent is UIElement text) { text.Opacity = value.Enabled ? 1 : 0.55; }
        }
        if (model.Icon is { } icon) { icon.Opacity = value.Enabled ? 1 : 0.45; }
        UpdateRowDelay(model);
        UpdateAmount(model);
        model.Editor?.Show(value);
        if (ReferenceEquals(model, _selected))
        {
            if (_paneSubtitle is { } subtitle && !model.IsPlugin)
            {
                var next = $"{_builtInLabel} · {Summary(model.Value)}";
                if (subtitle.Text != next) { subtitle.Text = next; }
            }
            else
            {
                RenderPaneHeader();
            }
        }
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
        _statusRate = state.Streams?.SampleRate;
        // A plugin that stopped or reloaded may come back with other values: read them again.
        if (_hintPluginId is { } hinted && _pluginStatus.GetValueOrDefault(hinted)?.Loaded != true) { _hintPluginId = null; _hintParameters = null; }
        var latency = PluginPresentation.ChainLatency(state.PluginLatencySamples, state.EffectLatencySamples, state.Streams?.SampleRate);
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
        if (_hintPluginId != change.Id) { return; }
        // The hint follows the plugin's own window: once its low-latency mode is
        // on, the suggestion goes (and the delay drops with the engine's report).
        var before = CurrentHint()?.Advice;
        if (change.Reset) { _hintPluginId = null; _hintParameters = null; }
        else if (_hintParameters is { } parameters)
        {
            var values = (change.Values ?? []).ToDictionary(value => value.ParamId);
            for (var i = 0; i < parameters.Count; i++)
            {
                if (values.TryGetValue(parameters[i].Id, out var value)) { parameters[i] = parameters[i] with { Value = value.Value, Text = value.Text }; }
            }
        }
        if (change.Reset || CurrentHint()?.Advice != before) { RenderPaneHeader(); }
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

    private void OpenBrowser()
    {
        _browser.Reset();
        _browserOpen = true;
        _browserPanel.Visibility = Visibility.Visible;
        _browserPanel.IsHitTestVisible = true;
        // Preserve the inline editor's layout while its native child is hidden;
        // the editors fade out under the browser rather than vanishing.
        _editors.IsEnabled = false;
        Motion.FadeTo(_editors, 0, Motion.Fast);
        Motion.Enter(_browserPanel);
        _browser.PlayEntrance();
        UpdateSuspension();
        BrowserVisibilityChanged?.Invoke(this, EventArgs.Empty);
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
        {
            if (IsBrowserOpen) { _browser.FocusSearch(); }
        });
    }

    /// <summary>
    /// Closes Add effect. Closed by the user (<paramref name="restoreFocus"/>),
    /// it fades away as the editors come back; closed because the view changed,
    /// it goes at once, so it never fades over another page.
    /// </summary>
    public bool CloseBrowser(bool restoreFocus = true)
    {
        if (!IsBrowserOpen) { return false; }
        _browserOpen = false;
        _browserPanel.IsHitTestVisible = false;
        _editors.IsEnabled = true;
        void Hide()
        {
            if (_browserOpen) { return; }
            _browserPanel.Visibility = Visibility.Collapsed;
            UpdateSuspension();
        }
        if (restoreFocus)
        {
            // One after the other: two translucent layers crossfading read as a smear.
            Motion.Exit(_browserPanel, Hide, dy: Motion.Rise / 2);
            Motion.FadeTo(_editors, 1, Motion.Medium, delay: Motion.Fast);
        }
        else
        {
            Motion.FadeTo(_editors, 1, TimeSpan.Zero);
            Hide();
        }
        UpdateSuspension();
        BrowserVisibilityChanged?.Invoke(this, EventArgs.Empty);
        if (restoreFocus) { _add.Focus(FocusState.Programmatic); }
        return true;
    }

    private void Overlay(bool open)
    {
        _overlays = Math.Max(0, _overlays + (open ? 1 : -1));
        UpdateSuspension();
    }

    private void UpdateSuspension()
    {
        if (_host is { } host)
        {
            // Until the browser has finished fading out: the native editor would cover it.
            host.Suspended = !_surfaceActive || _overlays > 0 || _browserPanel.Visibility == Visibility.Visible
                || _view is ChainView.List or ChainView.Hidden;
        }
        UpdateAnalysisPolling();
    }

    private void UpdateAnalysisPolling()
    {
        var dockedVisible = _surfaceActive && _overlays == 0 && !IsBrowserOpen && _view is ChainView.Split or ChainView.Editor
            && (_selected?.Editor is not null || (_selected is null && OverviewSignal is not null));
        var poppedVisible = _effects.Any(m => m.Window is { Visible: true } && m.Editor is not null);
        var active = _readAnalysis is not null && _activeSampleRate is > 0 && IsLoaded && (dockedVisible || poppedVisible);
        if (active)
        {
            if (!_analysisTimer.IsEnabled) { _analysisTimer.Start(); }
        }
        else if (_analysisTimer.IsEnabled)
        {
            _analysisTimer.Stop();
        }
    }

    private void ClearAnalysis()
    {
        _lastAnalysisSequence = 0;
        OverviewSignal?.Invoke(null);
        _lastAnalysisLive = false;
        foreach (var model in _effects) { model.Editor?.SetAnalysis(null, -1); }
    }

    private void PollAnalysis()
    {
        if (_readAnalysis is not { } read || !read(_analysis)) { return; }
        if (_analysis.Sequence == _lastAnalysisSequence && _analysis.Live == _lastAnalysisLive) { return; }
        _lastAnalysisSequence = _analysis.Sequence;
        _lastAnalysisLive = _analysis.Live;
        if (_selected is null && _surfaceActive) { OverviewSignal?.Invoke(_analysis.Live ? _analysis : null); }
        var dockedVisible = _surfaceActive && !IsBrowserOpen && _view is ChainView.Split or ChainView.Editor;
        for (var i = 0; i < _effects.Count; i++)
        {
            var model = _effects[i];
            if (model.Editor is not { } editor) { continue; }
            if (model.Window is { Visible: true } || (model.Window is null && dockedVisible && ReferenceEquals(model, _selected)))
            {
                editor.SetAnalysis(_analysis.Live ? _analysis : null, i);
            }
        }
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
        var vendor = model.SeparateWindow ? $"{model.Value.Plugin!.Vendor} · popped out" : model.Value.Plugin!.Vendor;
        return EffectAmount.WithAmount(vendor, model.Value);
    }

    /// <summary>A row's second line: the effect's settings, or its amount while the wheel or keys change it.</summary>
    private string RowSummary(Model model) => model.Adjusting ? EffectAmount.Label(model.Value) : Summary(model);

    private static string Summary(EffectConfig value) => EffectAmount.WithAmount(SettingsSummary(value), value);

    private static string SettingsSummary(EffectConfig value) => value.Kind switch
    {
        EffectKind.Gain => $"{value.GainDb:+0.#;-0.#;0} dB",
        EffectKind.HighPass => value.SlopeDb != 12 ? $"{value.FrequencyHz:0} Hz · {value.SlopeDb:0} dB/oct" : $"{value.FrequencyHz:0} Hz",
        EffectKind.Equalizer => value.Bands switch
        {
            null => $"{value.FrequencyHz:0} Hz · {value.GainDb:+0.#;-0.#;0} dB",
            { Count: 0 } => "Flat",
            var bands => FormatEqSummary(bands)
        },
        EffectKind.Gate => (value.RangeDb > -100
            ? $"Threshold {value.ThresholdDb:0} dB · {value.RangeDb:0} dB range"
            : $"Threshold {value.ThresholdDb:0} dB") + (value.VoiceAware ? " · voice only" : ""),
        EffectKind.NoiseSuppression => NoiseGuide.Summary(value),
        EffectKind.Compressor => value.Mix < 99.5f
            ? $"{value.Ratio:0.#}:1 · {value.ThresholdDb:0} dB · {value.Mix:0}% mix"
            : $"{value.Ratio:0.#}:1 · {value.ThresholdDb:0} dB",
        _ => Math.Abs(value.GainDb) >= 0.1f
            ? $"Ceiling {value.CeilingDb:0.#} dB · {value.GainDb:+0.#;-0.#;0} dB drive"
            : $"Ceiling {value.CeilingDb:0.#} dB"
    };

    private static string FormatEqSummary(IReadOnlyList<EqBand> bands)
    {
        var on = bands.Count(b => b.Enabled);
        var dyn = bands.Any(b => b.Enabled && b.IsDynamic);
        var countText = on == bands.Count ? $"{on} band{(on == 1 ? "" : "s")}" : $"{on} of {bands.Count} bands on";
        return dyn ? $"{countText} · dynamic" : countText;
    }

    /// <summary>The delay this effect adds to the audio right now, in milliseconds: a plugin's reported latency, or inline noise suppression's.</summary>
    private double DelayMs(Model model) =>
        model.IsPlugin
            ? PluginPresentation.EffectDelayMs(_pluginStatus.GetValueOrDefault(model.Value.Plugin!.Id), _statusRate ?? _activeSampleRate,
                model.Value.Enabled, _bypass.IsChecked == true)
            : NoiseGuide.DelayMs(model.Value, _bypass.IsChecked == true);

    private void UpdateDelays()
    {
        foreach (var model in _effects) { UpdateRowDelay(model); }
        if (_selected?.IsPlugin == true) { RenderPaneHeader(); }
    }

    private void UpdateRowDelay(Model model)
    {
        if (model.Delay is not { } delay) { return; }
        var ms = DelayMs(model);
        var text = PluginPresentation.RowDelay(ms);
        if (delay.Text != (text ?? "")) { delay.Text = text ?? ""; }
        delay.Visibility = text is null ? Visibility.Collapsed : Visibility.Visible;
        var description = text is null ? null : PluginPresentation.RowDelayDescription(ms);
        ToolTipService.SetToolTip(delay, description);
        AutomationProperties.SetName(delay, description ?? "");
    }

    private void UpdateRowStatus(Model model)
    {
        if (model.Summary is { } summary) { summary.Text = RowSummary(model); }
        UpdateRowDelay(model);
        if (model.Status is not { } status || model.Value.Plugin is not { } plugin) { return; }
        var error = PluginError(plugin.Id);
        if (model.Retry is { } retry)
        {
            retry.Visibility = CanRetry(plugin.Id) ? Visibility.Visible : Visibility.Collapsed;
        }
        status.Visibility = error is null || error.StartsWith("Loading", StringComparison.Ordinal) ? Visibility.Collapsed : Visibility.Visible;
        ToolTipService.SetToolTip(status, error);
    }

    /// <summary>
    /// Brings the list in line with the chain. Rows are kept between renders, so
    /// the list's own transitions animate only what changed: an added row fades
    /// in as the rows below make room, a removed one fades out as they close the
    /// gap, and a moved one slides. <paramref name="replace"/> starts over, for a
    /// different chain (a preset).
    /// </summary>
    private void RenderRows(bool replace = false)
    {
        _syncingSelection = true;
        try
        {
            if (replace) { _rows.Clear(); }
            // Rows of removed effects, and rows set aside to be redrawn, go first.
            for (var i = _rows.Count - 1; i >= 0; i--)
            {
                if (_rows[i].Tag is not Model owner || !ReferenceEquals(owner.Row, _rows[i]) || !_effects.Contains(owner)) { _rows.RemoveAt(i); }
            }
            for (var i = 0; i < _effects.Count; i++)
            {
                var model = _effects[i];
                if (i < _rows.Count && ReferenceEquals(_rows[i].Tag, model)) { continue; }
                if (model.Row is { } existing && _rows.IndexOf(existing) > i)
                {
                    // Out of order: the row in the way is redrawn where it belongs.
                    ((Model)_rows[i].Tag).Row = null;
                    _rows.RemoveAt(i--);
                    continue;
                }
                model.Row = Row(model);
                _rows.Insert(i, model.Row);
            }
            while (_rows.Count > _effects.Count) { _rows.RemoveAt(_rows.Count - 1); }
            for (var i = 0; i < _effects.Count; i++) { Relabel(_effects[i], i); }
            _empty.Visibility = _effects.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
            _list.SelectedItem = _rows.FirstOrDefault(row => ReferenceEquals(row.Tag, _selected));
        }
        finally { _syncingSelection = false; }
    }

    private static Thickness RowPadding => new(0, 8, 0, 8);

    /// <summary>A row's names carry its position, which changes as effects are added, removed and moved.</summary>
    private void Relabel(Model model, int index)
    {
        if (model.Row is not { } row) { return; }
        var name = EffectName(model.Value);
        if (!row.Padding.Equals(RowPadding)) { row.Padding = RowPadding; }
        AutomationProperties.SetName(row, $"Edit {name} {index + 1}");
        AutomationProperties.SetHelpText(row, AmountHelp);
        if (_list.ContainerFromItem(row) is DependencyObject container)
        {
            AutomationProperties.SetName(container, $"Edit {name} {index + 1}");
            AutomationProperties.SetHelpText(container, AmountHelp);
        }
        if (model.Enabled is { } enabled) { AutomationProperties.SetName(enabled, $"Enable {name} {index + 1}"); }
        if (model.More is { } more) { AutomationProperties.SetName(more, $"Actions for {name} {index + 1}"); }
    }

    private Grid Row(Model model)
    {
        var name = EffectName(model.Value);
        // Sidebar row: icon, name and summary, then the row's actions, the
        // on/off switch and, in the List view, a chevron that opens the editor.
        var row = new Grid { Tag = model, ColumnSpacing = 12, Padding = RowPadding, Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent) };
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
        var summary = TextStyles.Text(RowSummary(model), TextStyles.SecondaryCaption);
        model.Summary = summary;
        text.Children.Add(summary);
        row.Children.Add(text); Grid.SetColumn(text, 1);

        // How much of the effect is heard, drawn in the row's bottom padding so
        // the row keeps its height. It shows while the amount is below 100%,
        // and on hover as a hint that the wheel changes it.
        model.AmountFill = new() { Width = new(model.Value.Mix, GridUnitType.Star) };
        model.AmountRest = new() { Width = new(100 - model.Value.Mix, GridUnitType.Star) };
        var amount = new Grid
        {
            Height = 3, VerticalAlignment = VerticalAlignment.Bottom, Margin = new(0, 0, 0, -6),
            IsHitTestVisible = false, Opacity = 0, ColumnDefinitions = { model.AmountFill, model.AmountRest },
        };
        var track = new Border { Style = TextStyles.Get("AmountTrackStyle") };
        Grid.SetColumnSpan(track, 2);
        amount.Children.Add(track);
        amount.Children.Add(new Border { Style = TextStyles.Get("AmountFillStyle") });
        model.Amount = amount;
        row.Children.Add(amount); Grid.SetColumn(amount, 1);
        row.PointerWheelChanged += (_, e) => OnRowWheel(model, e);

        var status = new FontIcon { Glyph = "\uE7BA", FontSize = 16, Foreground = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 255, 110, 90)), VerticalAlignment = VerticalAlignment.Center, Visibility = Visibility.Collapsed };
        model.Status = status;
        // "+N ms" beside the warning: an effect that delays the audio enough to notice.
        var delay = TextStyles.Text("", TextStyles.SecondaryCaption);
        delay.VerticalAlignment = VerticalAlignment.Center;
        delay.Visibility = Visibility.Collapsed;
        AutomationProperties.SetAutomationId(delay, "EffectDelay");
        model.Delay = delay;
        var marks = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, VerticalAlignment = VerticalAlignment.Center, Children = { delay, status } };
        row.Children.Add(marks); Grid.SetColumn(marks, 2);

        var more = new Button { Content = new FontIcon { Glyph = "\uE712", FontSize = 16 }, Width = 28, Height = 28, Style = TextStyles.Get("QuietButtonStyle"), VerticalAlignment = VerticalAlignment.Center };
        model.More = more;
        ToolTipService.SetToolTip(more, "Effect actions and amount");
        row.PointerEntered += (_, _) => { model.Hovered = true; UpdateAmount(model); };
        row.PointerExited += (_, _) => { model.Hovered = false; UpdateAmount(model); };

        // A compact switch, like an iOS settings row: on means the effect processes audio.
        var enabled = new ToggleSwitch
        {
            IsOn = model.Value.Enabled, OnContent = null, OffContent = null, MinWidth = 0, Width = 40,
            VerticalAlignment = VerticalAlignment.Center, HorizontalAlignment = HorizontalAlignment.Right,
        };
        ToolTipService.SetToolTip(enabled, "Turn this effect on or off without removing it");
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
        };
        var menu = new MenuFlyout();
        Action? afterClose = null;
        void AfterMenuCloses(Action action)
        {
            afterClose = action;
            menu.Hide();
        }
        // Filled as it opens: the row outlives moves and pop-outs, so what the
        // menu offers is read from the chain as it is now.
        menu.Opening += (_, _) => { Overlay(true); FillRowMenu(menu, model, AfterMenuCloses); };
        menu.Closed += (_, _) =>
        {
            Overlay(false);
            var action = afterClose;
            afterClose = null;
            if (_effects.Contains(model)) { action?.Invoke(); }
        };
        more.Flyout = menu;
        row.Children.Add(more); Grid.SetColumn(more, 3);
        UpdateRowStatus(model);
        UpdateAmount(model, animate: false);
        row.DoubleTapped += (_, e) =>
        {
            // A double-click on a row control should only activate that control.
            if (FromRowControl(e.OriginalSource, row)) { return; }
            if (PreferPopOut) { OpenSeparately(model); e.Handled = true; }
        };
        return row;
    }

    // ---- Amount ------------------------------------------------------------

    private const string AmountHelp = "Use the wheel or +/- to change the amount. Hold Shift for fine steps. Ctrl+wheel scrolls the list.";

    /// <summary>
    /// The wheel over a row changes how much of that effect is heard, in 5%
    /// steps (1% with Shift, like the editors' knobs), without selecting it.
    /// Ctrl and the wheel scroll the list instead, for a chain taller than it.
    /// </summary>
    private void OnRowWheel(Model model, PointerRoutedEventArgs e)
    {
        if (model.Row is not { } row) { return; }
        var properties = e.GetCurrentPoint(row).Properties;
        if (properties.IsHorizontalMouseWheel || properties.MouseWheelDelta == 0) { return; }
        e.Handled = true;
        if (e.KeyModifiers.HasFlag(Windows.System.VirtualKeyModifiers.Control))
        {
            if (FindScrollViewer(_list) is { } scroller)
            {
                scroller.ChangeView(null, scroller.VerticalOffset - properties.MouseWheelDelta, null);
            }
            return;
        }
        // Precision touchpads send fractions of a notch: whole steps apply,
        // the rest waits for the next event.
        model.WheelRemainder += properties.MouseWheelDelta / 120.0;
        var steps = (int)Math.Truncate(model.WheelRemainder);
        model.WheelRemainder -= steps;
        if (steps == 0) { return; }
        var fine = e.KeyModifiers.HasFlag(Windows.System.VirtualKeyModifiers.Shift);
        for (var i = 0; i < Math.Abs(steps); i++) { StepAmount(model, Math.Sign(steps), fine); }
    }

    private static ScrollViewer? FindScrollViewer(DependencyObject root)
    {
        for (var i = 0; i < VisualTreeHelper.GetChildrenCount(root); i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if ((child as ScrollViewer ?? FindScrollViewer(child)) is { } scroller) { return scroller; }
        }
        return null;
    }

    private static int? AmountKeyStep(Windows.System.VirtualKey key) => key switch
    {
        Windows.System.VirtualKey.Add or (Windows.System.VirtualKey)187 => 1,       // numpad +, =/+ key
        Windows.System.VirtualKey.Subtract or (Windows.System.VirtualKey)189 => -1, // numpad -, -/_ key
        _ => null,
    };

    private static bool Fine() =>
        (InputKeyboardSource.GetKeyStateForCurrentThread(Windows.System.VirtualKey.Shift) & Windows.UI.Core.CoreVirtualKeyStates.Down) != 0;

    private void StepAmount(Model model, int direction, bool fine) => SetAmount(model, EffectAmount.Next(model.Value.Mix, direction, fine));

    private void SetAmount(Model model, float mix)
    {
        // Show the amount first, so the row's summary updates to it with the edit.
        if (_adjusting is { } previous && !ReferenceEquals(previous, model)) { EndAdjusting(); }
        _adjusting = model;
        model.Adjusting = true;
        _amountTimer.Stop(); _amountTimer.Start();
        if (Math.Abs(model.Value.Mix - mix) > 1e-3f) { UpdateEffect(model, model.Value with { Mix = mix }); }
        else if (model.Summary is { } summary) { summary.Text = RowSummary(model); UpdateAmount(model); }
    }

    private void EndAdjusting()
    {
        _amountTimer.Stop();
        if (_adjusting is not { } model) { return; }
        _adjusting = null;
        model.Adjusting = false;
        if (model.Summary is { } summary) { summary.Text = RowSummary(model); }
        UpdateAmount(model);
    }

    /// <summary>The amount bar follows the effect's amount; it shows below 100%, on hover and while adjusting.</summary>
    private static void UpdateAmount(Model model, bool animate = true)
    {
        if (model.Amount is not { } amount || model.AmountFill is not { } fill || model.AmountRest is not { } rest) { return; }
        var mix = Math.Clamp(model.Value.Mix, 0, 100);
        fill.Width = new(mix, GridUnitType.Star);
        rest.Width = new(100 - mix, GridUnitType.Star);
        var visible = mix < 99.5f || model.Hovered || model.Adjusting;
        var opacity = !visible ? 0 : model.Value.Enabled ? 1 : 0.45;
        if (animate) { Motion.FadeTo(amount, opacity, Motion.Fast); } else { amount.Opacity = opacity; }
    }

    private void FillRowMenu(MenuFlyout menu, Model model, Action<Action> afterMenuCloses)
    {
        menu.Items.Clear();
        var index = _effects.IndexOf(model);
        void Action(string label, string glyph, Action action, bool available = true)
        {
            var item = new MenuFlyoutItem { Text = label, Icon = new FontIcon { Glyph = glyph }, IsEnabled = available };
            // Removing a row also removes the flyout's anchor. Let WinUI
            // close the flyout and return focus before changing the rows.
            item.Click += (_, _) => afterMenuCloses(action);
            menu.Items.Add(item);
        }
        if (model.IsPlugin)
        {
            var pluginId = model.Value.Plugin!.Id;
            var retry = new MenuFlyoutItem { Text = "Retry", Icon = new FontIcon { Glyph = "" } };
            retry.Click += (_, _) => afterMenuCloses(() => PluginRetryRequested?.Invoke(this, pluginId));
            retry.Visibility = CanRetry(pluginId) ? Visibility.Visible : Visibility.Collapsed;
            model.Retry = retry;
            menu.Items.Add(retry);
            Action("Pop out", "\uE8A7", () => OpenSeparately(model), !model.SeparateWindow);
            Action("Dock", "\uE737", () => ShowInYap(model), model.SeparateWindow);
        }
        else
        {
            Action("Pop out", "", () => PopOut(model), model.Window is null);
            Action("Dock", "", () => Dock(model), model.Window is not null);
        }
        var amount = new MenuFlyoutSubItem { Text = $"Effect amount · {model.Value.Mix:0}%" };
        ToolTipService.SetToolTip(amount, AmountHelp);
        foreach (var percent in new[] { 0, 25, 50, 75, 100 })
        {
            var choice = new RadioMenuFlyoutItem
            {
                Text = percent switch { 0 => "0% · Original", 100 => "100% · Full effect", _ => $"{percent}%" },
                IsChecked = Math.Abs(model.Value.Mix - percent) < 0.01f,
            };
            choice.Click += (_, _) => SetAmount(model, percent);
            amount.Items.Add(choice);
        }
        menu.Items.Add(amount);
        menu.Items.Add(new MenuFlyoutSeparator());
        Action("Move up", "", () => Move(model, -1), index > 0);
        Action("Move down", "", () => Move(model, 1), index >= 0 && index < _effects.Count - 1);
        Action("Remove", "", () => Remove(model));
    }

    // ---- Pane ------------------------------------------------------------

    private void RenderPane()
    {
        var changed = !ReferenceEquals(_paneModel, _selected);
        _paneModel = _selected;
        RenderPaneContent();
        // Another effect's editor settles in; a re-render of the same one (a
        // status change, Parameters) does not move. A docked plugin's own window
        // cannot follow a XAML animation, so it shows at once.
        if (changed && _paneBody.Content is not PluginEditorHost && _pane.Child is UIElement content)
        {
            Motion.Enter(content, dy: Motion.Rise / 2, duration: Motion.Medium);
        }
    }

    private void RenderPaneContent()
    {
        _host = null; _parameters = null;
        foreach (var model in _effects) { if (model.Window is null) { model.Editor = null; } }
        RenderPaneHeader();
        if (_selected is not { } selected)
        {
            _paneBody.Content = Overview ?? Placeholder(_effects.Count == 0 ? "Add an effect to start your chain." : "Select an effect to edit it.");
            UpdateAnalysisPolling();
            return;
        }
        if (selected.IsPlugin) { _paneBody.Content = PluginBody(selected); UpdateAnalysisPolling(); return; }
        if (selected.Window is not null)
        {
            _paneBody.Content = Placeholder($"{EffectName(selected.Value)} is popped out.", ("Bring to front", () => PopOut(selected)), ("Dock", () => Dock(selected)));
            UpdateAnalysisPolling();
            return;
        }
        var editor = new EffectEditorView(selected.Value, EffectName(selected.Value), value => UpdateEffect(selected, value), _activeSampleRate, _capabilities);
        editor.SetHighContrast(_highContrast);
        selected.Editor = editor;
        RefreshVoiceChecks();
        _paneBody.Content = PaneScroller(editor, editor.FitHeight);
        UpdateAnalysisPolling();
    }

    private void RenderPaneHeader()
    {
        using var timing = ResizeProbe.Time("ChainEditor.RenderPaneHeader");
        if (_selected is not { } model) { _paneHeader.Content = null; _paneSubtitle = null; return; }
        var header = new Grid { ColumnSpacing = 12, MinHeight = 40 };
        // No badge: the effect's icon is beside it in the chain list already.
        header.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var titles = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
        titles.Children.Add(TextStyles.Text(EffectName(model.Value), TextStyles.Subtitle));
        var subtitle = model.IsPlugin
            ? $"{PluginLibrary.Format(model.Value.Plugin!.ClassId)} plugin · {model.Value.Plugin!.Vendor}" + (_pluginStatus.TryGetValue(model.Value.Plugin.Id, out var s) && s.LatencySamples > 0 && _activeSampleRate is { } rate ? $" · {s.LatencySamples * 1000.0 / rate:0.#} ms latency" : "")
            : $"{_builtInLabel} · {Summary(model.Value)}";
        var subtitleBlock = TextStyles.Text(subtitle, TextStyles.SecondaryCaption);
        _paneSubtitle = subtitleBlock;
        titles.Children.Add(subtitleBlock);
        header.Children.Add(titles);
        var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, VerticalAlignment = VerticalAlignment.Center };
        // Pop out is an icon (its tooltip and name say what it does); Dock keeps
        // its label, since a popped-out editor is the less familiar state.
        void Act(string text, string glyph, string automation, Action action, bool alwaysLabelled = false, bool iconOnly = false)
        {
            var content = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
            content.Children.Add(new FontIcon { Glyph = glyph, FontSize = 16 });
            if (!iconOnly && (LabelledActions || alwaysLabelled)) { content.Children.Add(new TextBlock { Text = text }); }
            var button = new Button { Content = content, Height = 32 };
            if (iconOnly) { button.Width = 36; button.Padding = new Thickness(0); }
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
                actions.Children.Add(HelpButton(model.Value));
                Act("Pop out", "\uE8A7", "Pop out plugin", () => OpenSeparately(model), iconOnly: true);
            }
            else { actions.Children.Add(HelpButton(model.Value)); Act("Dock", "\uE737", "Dock plugin", () => ShowInYap(model), true); }
        }
        else if (!model.IsPlugin)
        {
            actions.Children.Add(HelpButton(model.Value));
            if (model.Window is null) { Act("Pop out", "\uE8A7", "Pop out", () => PopOut(model), iconOnly: true); }
            else { Act("Dock", "\uE737", "Dock", () => Dock(model), true); }
        }
        header.Children.Add(actions); Grid.SetColumn(actions, 1);
        if (LatencyHintRow(model) is { } hint)
        {
            header.RowDefinitions.Add(new() { Height = GridLength.Auto });
            header.RowDefinitions.Add(new() { Height = GridLength.Auto });
            header.Children.Add(hint); Grid.SetRow(hint, 1); Grid.SetColumnSpan(hint, 2);
        }
        _paneHeader.Content = header;
    }

    // ---- Low-latency mode hint ----------------------------------------------

    /// <summary>
    /// The suggestion for the selected plugin, when it delays the audio by more
    /// than the row threshold and has a low-latency or zero-lookahead mode yap
    /// can recognise that is not in use. Null while its parameters load.
    /// </summary>
    private LatencyModeHint? CurrentHint() =>
        _selected is { IsPlugin: true } model && model.Value.Plugin!.Id == _hintPluginId && _hintParameters is { } parameters
        && DelayMs(model) > PluginPresentation.RowDelayThresholdMs
            ? LatencyModes.Find(parameters)
            : null;

    private FrameworkElement? LatencyHintRow(Model model)
    {
        if (!model.IsPlugin || PluginError(model.Value.Plugin!.Id) is not null || DelayMs(model) <= PluginPresentation.RowDelayThresholdMs) { return null; }
        var (id, name) = (model.Value.Plugin.Id, model.Value.Plugin.Name);
        if (_hintPluginId != id) { _ = LoadHintAsync(id); return null; }
        if (CurrentHint() is not { } hint) { return null; }

        var row = new Grid { ColumnSpacing = 8, Margin = new(0, 8, 0, 0) };
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        AutomationProperties.SetAutomationId(row, "LatencyModeHint");
        var icon = new FontIcon { Glyph = "", FontSize = 14, VerticalAlignment = VerticalAlignment.Center, Style = TextStyles.Get("TertiaryIconStyle") };
        row.Children.Add(icon);
        var text = TextStyles.Text(hint.Advice, TextStyles.SecondaryCaption, wrap: true);
        text.VerticalAlignment = VerticalAlignment.Center;
        row.Children.Add(text); Grid.SetColumn(text, 1);
        if (hint is { Target: { } target, Action: { } label } && Plugins is { } bridge)
        {
            var apply = new Button { Content = label, VerticalAlignment = VerticalAlignment.Center };
            AutomationProperties.SetName(apply, $"{label} {hint.Parameter.Title}");
            apply.Click += async (_, _) =>
            {
                apply.IsEnabled = false;
                try
                {
                    var shown = await bridge.SetParameterAsync(id, hint.Parameter.Id, target);
                    if (_hintPluginId == id && _hintParameters is { } parameters && parameters.FindIndex(p => p.Id == hint.Parameter.Id) is var index and >= 0)
                    {
                        parameters[index] = parameters[index] with { Value = target, Text = shown };
                    }
                    if (_selected?.Value.Plugin?.Id == id) { RenderPaneHeader(); }
                }
                catch (Exception error) when (error is EngineException or IOException or OperationCanceledException)
                {
                    apply.IsEnabled = true;
                    Message?.Invoke(this, $"{name}: {error.Message}");
                }
            };
            row.Children.Add(apply); Grid.SetColumn(apply, 2);
        }
        return row;
    }

    /// <summary>Reads the plugin's parameters once for the hint; later values come from parameter events.</summary>
    private async Task LoadHintAsync(string id)
    {
        if (Plugins is not { } bridge) { return; }
        _hintPluginId = id; _hintParameters = null;
        try
        {
            var parameters = (await bridge.ParametersAsync(id)).ToList();
            if (_hintPluginId != id) { return; }
            _hintParameters = parameters;
            if (_selected?.Value.Plugin?.Id == id && CurrentHint() is not null) { RenderPaneHeader(); }
        }
        // No parameter list (an older engine, or the plugin went away): no hint.
        catch (Exception error) when (error is EngineException or IOException or OperationCanceledException) { }
    }

    /// <summary>
    /// The info button beside Pop out: how to work this effect's graph and
    /// knobs, and the shortcuts that work anywhere. Built when it opens.
    /// </summary>
    private static Button HelpButton(EffectConfig value)
    {
        var name = EffectName(value);
        var flyout = new Flyout { Placement = Microsoft.UI.Xaml.Controls.Primitives.FlyoutPlacementMode.BottomEdgeAlignedRight };
        flyout.Opening += (_, _) => flyout.Content = HelpContent(value.Kind, name);
        var button = new Button
        {
            Content = new FontIcon { Glyph = "", FontSize = 16 },
            Width = 36, Height = 32, Padding = new Thickness(0), Flyout = flyout,
        };
        AutomationProperties.SetName(button, $"How to use {name}");
        ToolTipService.SetToolTip(button, "How to use it, and shortcuts");
        return button;
    }

    private static UIElement HelpContent(EffectKind kind, string name)
    {
        var body = new StackPanel { Spacing = 14, Width = 340 };
        var intro = new StackPanel { Spacing = 4 };
        intro.Children.Add(TextStyles.Text($"How to use {name}", TextStyles.BodyStrong));
        intro.Children.Add(TextStyles.Text(EffectHelp.Purpose(kind), TextStyles.SecondaryBody, wrap: true));
        body.Children.Add(intro);
        foreach (var section in EffectHelp.For(kind))
        {
            var block = new StackPanel { Spacing = 6 };
            block.Children.Add(TextStyles.Text(section.Title, TextStyles.BodyStrong));
            var grid = new Grid { ColumnSpacing = 12, RowSpacing = 6 };
            grid.ColumnDefinitions.Add(new() { Width = new GridLength(140) });
            grid.ColumnDefinitions.Add(new() { Width = new GridLength(1, GridUnitType.Star) });
            for (var i = 0; i < section.Tips.Count; i++)
            {
                grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
                var gesture = TextStyles.Text(section.Tips[i].Gesture, TextStyles.Body, wrap: true);
                var does = TextStyles.Text(section.Tips[i].Does, TextStyles.SecondaryBody, wrap: true);
                grid.Children.Add(gesture); Grid.SetRow(gesture, i);
                grid.Children.Add(does); Grid.SetRow(does, i); Grid.SetColumn(does, 1);
            }
            block.Children.Add(grid);
            body.Children.Add(block);
        }
        return new ScrollViewer { Content = body, MaxHeight = 520, VerticalScrollBarVisibility = ScrollBarVisibility.Auto, Padding = new Thickness(0, 0, 12, 0) };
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
            return Placeholder($"{plugin.Name} is popped out. Closing its window docks it again.",
                ("Bring to front", () => OpenSeparately(model)), ("Dock", () => ShowInYap(model)));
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
        host.NeedsRoom += (_, room) => { if (ReferenceEquals(_host, host)) { RoomNeeded?.Invoke(this, room); } };
        host.PopOutRequested += (_, _) => OpenSeparately(model);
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

    // The engine moves the plugin's live window between the pane and the
    // desktop. The pane changes only after the window has moved: taking the
    // docked host away first would close the editor, and reopening it would
    // reset and flicker.
    private async void OpenSeparately(Model model)
    {
        if (!model.IsPlugin) { PopOut(model); return; }
        var plugin = model.Value.Plugin!;
        if (Plugins is not { } bridge) { Message?.Invoke(this, "Connect to the audio engine to open the plugin window."); return; }
        try
        {
            await bridge.OpenEditorAsync(plugin.Id);
            if (model.SeparateWindow) { return; } // Only brought to the front, or its event came first.
            model.SeparateWindow = true;
            UpdateRowStatus(model);
            RenderRows();
            if (ReferenceEquals(model, _selected)) { RenderPane(); }
        }
        catch (Exception error) when (error is EngineException or IOException) { Message?.Invoke(this, $"{plugin.Name}: {error.Message}"); RenderPane(); }
    }

    private void ShowInYap(Model model)
    {
        if (model.Value.Plugin is null || Plugins is null) { return; }
        model.SeparateWindow = false;
        // As a plugin view, not its parameters, or nothing would take the
        // window in and it would be left behind on the desktop.
        model.ShowParameters = false;
        _selected = model;
        UpdateRowStatus(model);
        RenderRows(); RenderPane();
        if (_view == ChainView.List) { EditRequested?.Invoke(this, EventArgs.Empty); }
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
        var editor = new EffectEditorView(model.Value, EffectName(model.Value), value => UpdateEffect(model, value), _activeSampleRate, _capabilities);
        editor.SetHighContrast(_highContrast);
        model.Editor = editor;
        RefreshVoiceChecks();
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
        window.VisibilityChanged += (_, _) => UpdateAnalysisPolling();
        window.Closed += (_, _) =>
        {
            model.Appearance?.Close(); model.Appearance = null; model.Window = null; model.Reflow = null; model.Editor = null;
            DispatcherQueue.TryEnqueue(() => { if (IsLoaded) { RenderRows(); if (ReferenceEquals(model, _selected)) { RenderPane(); } else { UpdateAnalysisPolling(); } } });
        };
        RenderRows(); if (ReferenceEquals(model, _selected)) { RenderPane(); }
        UpdateAnalysisPolling();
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
            void UpdateGrip() => Motion.FadeTo(line, hovered || _start is not null || FocusState != FocusState.Unfocused ? 0.7 : 0);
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
