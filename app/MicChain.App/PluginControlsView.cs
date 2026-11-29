using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;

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
/// yap's own controls for a hosted plugin: a button for the plugin's native
/// window, and a slider per parameter. Values follow edits made in the native
/// window, and edits here show up there.
/// </summary>
public sealed class PluginControlsView : UserControl
{
    /// <summary>Parameters shown at once; the filter finds the rest.</summary>
    private const int MaxShown = 64;

    private readonly PluginRef _plugin;
    private readonly IPluginBridge? _bridge;
    private readonly StackPanel _list = new() { Spacing = 4 };
    private readonly TextBlock _status = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly TextBox _filter = new() { PlaceholderText = "Find a parameter", Visibility = Visibility.Collapsed };
    private readonly CheckBox _showAll = new() { Content = "Show editor-only and MIDI parameters", Visibility = Visibility.Collapsed };
    private readonly Button _window = new() { Visibility = Visibility.Collapsed };
    private readonly Dictionary<uint, (Slider Slider, TextBlock Text)> _rows = [];
    private readonly Dictionary<uint, double> _pending = [];
    private readonly DispatcherTimer _send = new() { Interval = TimeSpan.FromMilliseconds(40) };
    private IReadOnlyList<PluginParameter> _parameters = [];
    private bool _updating;
    private bool _editorOpen;
    private string? _error;

    public PluginControlsView(PluginRef plugin, IPluginBridge? bridge, bool editorOpen, string? error)
    {
        _plugin = plugin;
        _bridge = bridge;
        _editorOpen = editorOpen;
        _error = error;
        AutomationProperties.SetAutomationId(this, "PluginControls");
        AutomationProperties.SetName(_window, "Plugin window");
        _window.Click += async (_, _) => await ToggleWindowAsync();
        _filter.TextChanged += (_, _) => Render();
        _showAll.Checked += (_, _) => Render(); _showAll.Unchecked += (_, _) => Render();
        _send.Tick += async (_, _) => await FlushAsync();
        var root = new StackPanel { Spacing = 12 };
        var header = new Grid { ColumnSpacing = 8 };
        header.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var title = TextStyles.Text("Parameters", TextStyles.BodyStrong);
        title.VerticalAlignment = VerticalAlignment.Center;
        header.Children.Add(title);
        header.Children.Add(_window); Grid.SetColumn(_window, 1);
        root.Children.Add(header);
        root.Children.Add(_status);
        root.Children.Add(_filter);
        root.Children.Add(_showAll);
        root.Children.Add(_list);
        Content = root;
        UpdateWindowButton();
        Loaded += async (_, _) => await ReloadAsync();
        Unloaded += (_, _) => _send.Stop();
    }

    public string Id => _plugin.Id;

    public void SetEditorOpen(bool open) { _editorOpen = open; UpdateWindowButton(); }

    public async void SetError(string? error)
    {
        if (_error == error) { return; }
        var wasBroken = _error is not null;
        _error = error;
        UpdateWindowButton();
        if (wasBroken && error is null) { await ReloadAsync(); }
        else if (error is not null) { _status.Text = error; }
    }

    /// <summary>Applies values the plugin's own window changed.</summary>
    public void Apply(PluginParametersChanged change)
    {
        if (change.Reset) { _ = ReloadAsync(); return; }
        _updating = true;
        try
        {
            foreach (var value in change.Values ?? [])
            {
                if (_pending.ContainsKey(value.ParamId)) { continue; } // our own edit wins
                if (_rows.TryGetValue(value.ParamId, out var row))
                {
                    row.Slider.Value = value.Value;
                    row.Text.Text = value.Text;
                }
            }
        }
        finally { _updating = false; }
    }

    private void UpdateWindowButton()
    {
        _window.Content = _editorOpen ? "Close plugin window" : "Open plugin window";
        _window.IsEnabled = _bridge is not null && _error is null;
    }

    private async Task ToggleWindowAsync()
    {
        if (_bridge is null) { return; }
        try
        {
            if (_editorOpen) { await _bridge.CloseEditorAsync(_plugin.Id); _editorOpen = false; }
            else { await _bridge.OpenEditorAsync(_plugin.Id); _editorOpen = true; }
            UpdateWindowButton();
        }
        catch (EngineException error) { _status.Text = error.Message; }
        catch (IOException error) { _status.Text = error.Message; }
    }

    private async Task ReloadAsync()
    {
        if (_bridge is null) { _status.Text = "Connect to the audio engine to edit this plugin."; return; }
        if (_error is not null) { _status.Text = _error; _list.Children.Clear(); return; }
        _status.Text = "Loading parameters…";
        try
        {
            _parameters = await _bridge.ParametersAsync(_plugin.Id);
            Render();
        }
        catch (EngineException error) { _status.Text = error.Message; }
        catch (IOException error) { _status.Text = error.Message; }
    }

    private void Render()
    {
        _list.Children.Clear(); _rows.Clear();
        var usable = _parameters.Where(p => !p.Hidden && !p.Bypass).ToList();
        var sound = usable.Where(p => p.CanAutomate && !p.Title.StartsWith("MIDI", StringComparison.OrdinalIgnoreCase)).ToList();
        var visible = _showAll.IsChecked == true || sound.Count == 0 ? usable : sound;
        _showAll.Visibility = usable.Count > sound.Count && sound.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        _filter.Visibility = visible.Count > 12 ? Visibility.Visible : Visibility.Collapsed;
        var query = _filter.Text.Trim();
        var matching = query.Length == 0 ? visible
            : visible.Where(p => p.Title.Contains(query, StringComparison.OrdinalIgnoreCase)).ToList();
        foreach (var parameter in matching.Take(MaxShown)) { _list.Children.Add(Row(parameter)); }
        _status.Text = visible.Count == 0
            ? "This plugin has no adjustable parameters here; use its own window."
            : matching.Count > MaxShown
                ? $"Showing {MaxShown} of {matching.Count} parameters. Type to find others, or use the plugin window."
                : string.Empty;
        _status.Visibility = _status.Text.Length == 0 ? Visibility.Collapsed : Visibility.Visible;
    }

    private Grid Row(PluginParameter parameter)
    {
        var row = new Grid { ColumnSpacing = 12, MaxWidth = 960, HorizontalAlignment = HorizontalAlignment.Stretch };
        row.ColumnDefinitions.Add(new() { Width = new(180) });
        row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        row.ColumnDefinitions.Add(new() { Width = new(96) });
        var title = string.IsNullOrEmpty(parameter.Units) ? parameter.Title : $"{parameter.Title} ({parameter.Units})";
        var name = TextStyles.Text(title, TextStyles.Body);
        name.VerticalAlignment = VerticalAlignment.Center;
        ToolTipService.SetToolTip(name, title);
        row.Children.Add(name);
        var slider = new Slider
        {
            Minimum = 0, Maximum = 1, Value = parameter.Value,
            StepFrequency = parameter.StepCount > 0 ? 1.0 / parameter.StepCount : 0.001,
            SmallChange = parameter.StepCount > 0 ? 1.0 / parameter.StepCount : 0.01,
            IsEnabled = !parameter.ReadOnly, IsThumbToolTipEnabled = false,
            VerticalAlignment = VerticalAlignment.Center,
        };
        AutomationProperties.SetName(slider, $"{parameter.Title} parameter");
        var text = TextStyles.Text(parameter.Text, TextStyles.SecondaryCaption);
        text.VerticalAlignment = VerticalAlignment.Center;
        slider.ValueChanged += (_, e) => Changed(parameter.Id, e);
        row.Children.Add(slider); Grid.SetColumn(slider, 1);
        row.Children.Add(text); Grid.SetColumn(text, 2);
        _rows[parameter.Id] = (slider, text);
        return row;
    }

    private void Changed(uint id, RangeBaseValueChangedEventArgs e)
    {
        if (_updating || Math.Abs(e.NewValue - e.OldValue) < 1e-9) { return; }
        _pending[id] = e.NewValue;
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
                if (_rows.TryGetValue(id, out var row)) { row.Text.Text = text; }
            }
            catch (EngineException error) { _status.Text = error.Message; _status.Visibility = Visibility.Visible; }
            catch (IOException) { }
            if (_pending.TryGetValue(id, out var latest) && latest == value) { _pending.Remove(id); }
        }
        if (_pending.Count > 0) { _send.Start(); }
    }
}
