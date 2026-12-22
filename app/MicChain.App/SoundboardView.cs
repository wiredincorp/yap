using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Shapes = Microsoft.UI.Xaml.Shapes;
using MicChain.EngineClient;
using Windows.ApplicationModel.DataTransfer;
using Windows.System;

namespace MicChain.App;

/// <summary>
/// The soundboard: a pad per sound that plays it into the mic (and the
/// monitor), number keys for the first nine, and a trim editor with the
/// sound's waveform. Sounds are added from a picker or dropped on the page
/// (audio, or the sound of a video); a picture dropped on a pad goes on it.
/// Pads come in three sizes or a list, and move by dragging them (or with
/// Ctrl+Shift+arrow keys).
/// </summary>
internal sealed class SoundboardView : UserControl
{
    private readonly IMixerHost _host;
    private readonly SoundboardStore _store;
    private readonly Border _card = TextStyles.Card();
    private readonly PadPanel _pads = new();
    private readonly ScrollViewer _padScroll;
    private readonly TextBlock _count = TextStyles.Text("", TextStyles.SecondaryCaption);
    private readonly ProgressBar _importProgress = new() { Minimum = 0, Maximum = 1, Height = 3, MinHeight = 3, Visibility = Visibility.Collapsed, VerticalAlignment = VerticalAlignment.Bottom, Margin = new(0, 0, 0, -6) };
    private readonly Grid _toolbar = new() { ColumnSpacing = 8, Margin = new(0, 0, 0, 8) };
    private readonly Slider _volume = new() { Width = 120, Minimum = 0, Maximum = 200, StepFrequency = 1, SmallChange = 5, LargeChange = 10, IsThumbToolTipEnabled = false };
    private readonly TextBlock _volumeText = TextStyles.Text("100%", TextStyles.SecondaryCaption);
    private readonly StackPanel _volumeGroup;
    private readonly Border _views;
    private readonly Dictionary<SoundboardViewMode, RadioButton> _viewButtons = [];
    private readonly Button _sortByColor = new() { Height = 32, CornerRadius = new(8), Visibility = Visibility.Collapsed };
    private readonly Button _stopAll = new() { Height = 32, CornerRadius = new(8) };
    private readonly Button _add = new() { Height = 32, CornerRadius = new(8), Style = TextStyles.Get("AccentButtonStyle") };
    private readonly DispatcherTimer _poll = new() { Interval = TimeSpan.FromMilliseconds(80) };
    private readonly DispatcherTimer _volumeSend = new() { Interval = TimeSpan.FromMilliseconds(120) };
    private readonly Dictionary<string, SoundPad> _padById = [];
    private readonly Dictionary<string, double> _playing = [];
    private readonly Dictionary<string, ImageSource> _pictures = [];
    private SoundboardViewMode _mode;
    private TrimEditor? _trim;
    private int _importing;
    private string? _importStatus;
    private bool _settingView;
    private int _toolbarBand = -1;
    private DateTime _lastWheelStep;
    private string? _dropTarget;
    private DropKind _dropKind;

    private enum DropKind { None, Picture, Sounds, PicturesOnly }

    public SoundboardView(IMixerHost host, SoundboardStore store, SoundboardViewMode mode = SoundboardViews.Default)
    {
        _host = host;
        _store = store;
        _mode = mode;
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        VerticalContentAlignment = VerticalAlignment.Stretch;

        _sortByColor.Content = MixerPages.Label("\uE8CB", "Sort by color");
        AutomationProperties.SetAutomationId(_sortByColor, "SortByColor");
        AutomationProperties.SetName(_sortByColor, "Sort by color");
        ToolTipService.SetToolTip(_sortByColor, "Group matching colors together, with uncolored pads last");
        _sortByColor.Click += (_, _) => SortByColor();
        _stopAll.Content = MixerPages.Label("\uE71A", "Stop all");
        ToolTipService.SetToolTip(_stopAll, "Stop every sound (Esc)");
        _stopAll.Click += async (_, _) => await StopAsync(null);
        _add.Content = MixerPages.Label("\uE710", "Add sounds");
        ToolTipService.SetToolTip(_add, "Add audio files, or the sound of a video");
        AutomationProperties.SetAutomationId(_add, "AddSounds");
        _add.Click += async (_, _) => await PickAsync();
        _volume.Value = Math.Round(store.Volume * 100);
        _volumeText.Width = 36;
        _volumeText.TextAlignment = TextAlignment.Right;
        _volumeText.Text = $"{_volume.Value:0}%";
        AutomationProperties.SetName(_volume, "Soundboard volume");
        ToolTipService.SetToolTip(_volume, "Soundboard volume. Double-click for 100%.");
        _volume.ValueChanged += (_, e) =>
        {
            _volumeText.Text = $"{e.NewValue:0}%";
            _store.Volume = e.NewValue / 100;
            _volumeSend.Stop(); _volumeSend.Start();
        };
        _volume.DoubleTapped += (_, _) => _volume.Value = 100;
        _volumeSend.Tick += async (_, _) => { _volumeSend.Stop(); _store.Save(); await SendVolumeAsync(); };
        _volumeGroup = new StackPanel
        {
            Orientation = Orientation.Horizontal, Spacing = 8, Margin = new(0, 0, 4, 0),
            Children = { new FontIcon { Glyph = "\uE767", FontSize = 14, VerticalAlignment = VerticalAlignment.Center, Style = TextStyles.Get("TertiaryIconStyle") }, _volume, _volumeText },
        };
        _volume.VerticalAlignment = _volumeText.VerticalAlignment = VerticalAlignment.Center;
        _views = BuildViewSwitch();
        _count.VerticalAlignment = VerticalAlignment.Center;
        _count.Margin = new(4, 0, 0, 0);
        var leftTools = new StackPanel
        {
            Orientation = Orientation.Horizontal, Spacing = 8, VerticalAlignment = VerticalAlignment.Center,
            Children = { _views, _sortByColor, _count },
        };
        var rightTools = new StackPanel
        {
            Orientation = Orientation.Horizontal, Spacing = 8, VerticalAlignment = VerticalAlignment.Center,
            HorizontalAlignment = HorizontalAlignment.Right,
            Children = { _volumeGroup, _stopAll, _add },
        };
        _toolbar.ColumnSpacing = 12;
        _toolbar.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        _toolbar.ColumnDefinitions.Add(new());
        _toolbar.Children.Add(leftTools);
        _toolbar.Children.Add(rightTools); Grid.SetColumn(rightTools, 1);
        _toolbar.Children.Add(_importProgress); Grid.SetColumnSpan(_importProgress, 2);
        AutomationProperties.SetName(_add, "Add sounds");
        AutomationProperties.SetName(_stopAll, "Stop all sounds");
        AutomationProperties.SetName(_importProgress, "Adding sounds");
        SizeChanged += (_, e) => ApplyToolbarBand(BandFor(e.NewSize.Width));

        _padScroll = new ScrollViewer { Content = _pads, HorizontalScrollMode = ScrollMode.Disabled, VerticalScrollBarVisibility = ScrollBarVisibility.Auto, Padding = new(0, 0, 4, 0) };
        _pads.Mode = _mode;
        _pads.VerticalAlignment = VerticalAlignment.Top;
        _pads.Moved += OnPadMoved;
        // Arrow keys move focus between pads in their grid.
        _pads.XYFocusKeyboardNavigation = XYFocusKeyboardNavigationMode.Enabled;
        AutomationProperties.SetName(_pads, "Sounds");
        // Ctrl + mouse wheel resizes the pads, as Ctrl+Plus and Ctrl+Minus do.
        _padScroll.AddHandler(PointerWheelChangedEvent, new PointerEventHandler((_, e) =>
        {
            if (!e.KeyModifiers.HasFlag(VirtualKeyModifiers.Control)) { return; }
            e.Handled = true;
            if (DateTime.UtcNow - _lastWheelStep < TimeSpan.FromMilliseconds(160)) { return; }
            var delta = e.GetCurrentPoint(_padScroll).Properties.MouseWheelDelta;
            if (delta == 0) { return; }
            _lastWheelStep = DateTime.UtcNow;
            SetMode(SoundboardViews.Step(_mode, Math.Sign(delta)));
        }), true);
        var root = new Grid();
        root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        root.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        root.Children.Add(_toolbar);
        root.Children.Add(_card); Grid.SetRow(_card, 1);
        Content = root;

        // Drop sounds or videos anywhere on the page; a picture goes on the pad it is dropped on.
        AllowDrop = true;
        DragEnter += async (_, e) => await ClassifyDropAsync(e, null);
        DragOver += (_, e) =>
        {
            if (!e.DataView.Contains(StandardDataFormats.StorageItems)) { return; }
            e.AcceptedOperation = _dropKind == DropKind.Sounds ? DataPackageOperation.Copy : DataPackageOperation.None;
            if (_dropKind == DropKind.Sounds) { e.DragUIOverride.Caption = "Add to the soundboard"; }
            else if (_dropKind is DropKind.PicturesOnly or DropKind.Picture) { e.DragUIOverride.Caption = "Drop a picture on a pad"; }
        };
        Drop += async (_, e) =>
        {
            if (!e.DataView.Contains(StandardDataFormats.StorageItems)) { return; }
            var paths = await DroppedPathsAsync(e.DataView);
            var sounds = paths.Where(path => !SoundboardStore.IsImage(path)).ToArray();
            if (sounds.Length == 0 && paths.Count > 0) { _host.ShowMessage("Drop a picture onto a pad to put it on that sound."); return; }
            await ImportAsync(sounds);
        };
        // 1 to 9 play the first nine pads; Esc stops everything (or puts back a pad being moved).
        KeyDown += async (_, e) =>
        {
            if (_trim is not null || FocusManager.GetFocusedElement(XamlRoot) is TextBox) { return; }
            var control = IsDown(VirtualKey.Control);
            var shift = IsDown(VirtualKey.Shift);
            if (e.Key == VirtualKey.Escape && _pads.IsDragging) { e.Handled = true; _pads.CancelDrag(); return; }
            if (e.Key == VirtualKey.Escape && _padById.Values.Any(pad => pad.Playing)) { e.Handled = true; await StopAsync(null); return; }
            if (control && shift && e.Key is VirtualKey.Left or VirtualKey.Right or VirtualKey.Up or VirtualKey.Down && FocusedPad() is { } focused)
            {
                e.Handled = true;
                var (dx, dy) = e.Key switch { VirtualKey.Left => (-1, 0), VirtualKey.Right => (1, 0), VirtualKey.Up => (0, -1), _ => (0, 1) };
                MovePad(focused, Reorder.Step(IndexOf(focused), _store.Clips.Count, _pads.Columns, dx, dy));
                return;
            }
            if (control && !shift && e.Key is (VirtualKey)187 or VirtualKey.Add) { e.Handled = true; SetMode(SoundboardViews.Step(_mode, 1)); return; }
            if (control && !shift && e.Key is (VirtualKey)189 or VirtualKey.Subtract) { e.Handled = true; SetMode(SoundboardViews.Step(_mode, -1)); return; }
            if (control || IsDown(VirtualKey.Menu)) { return; }
            var number = e.Key switch
            {
                >= VirtualKey.Number1 and <= VirtualKey.Number9 => e.Key - VirtualKey.Number1,
                >= VirtualKey.NumberPad1 and <= VirtualKey.NumberPad9 => e.Key - VirtualKey.NumberPad1,
                _ => -1,
            };
            if (number >= 0 && number < _store.Clips.Count) { e.Handled = true; await PlayAsync(_store.Clips[number]); }
        };
        _poll.Tick += async (_, _) => await PollAsync();
        Unloaded += (_, _) => { _poll.Stop(); _trim?.StopPreview(); };
        // Pads and toolbar tracks take their colours when built: refresh them for a new theme.
        ActualThemeChanged += (_, _) =>
        {
            _views.Background = SoundPad.ThemeBrush("SegmentTrackBrush", ActualTheme);
            if (_trim is null) { Render(); }
        };
        Loaded += (_, _) => _views.Background = SoundPad.ThemeBrush("SegmentTrackBrush", ActualTheme);
        Render();
    }

    private static bool IsDown(VirtualKey key) =>
        (InputKeyboardSource.GetKeyStateForCurrentThread(key) & Windows.UI.Core.CoreVirtualKeyStates.Down) != 0;

    /// <summary>The view was switched (pad size or list), to keep in ui.json.</summary>
    public event EventHandler<SoundboardViewMode>? ViewModeChanged;

    /// <summary>The global hotkey that plays a sound, by its id, shown on its pad; null when none.</summary>
    public Func<string, string?>? HotkeyFor
    {
        get => _hotkeyFor;
        set { _hotkeyFor = value; RefreshHotkeys(); }
    }
    private Func<string, string?>? _hotkeyFor;

    /// <summary>Hotkeys changed in Settings: pads show the new keys.</summary>
    public void RefreshHotkeys()
    {
        if (_trim is null) { Render(keepFocus: true); }
    }

    /// <summary>Sets the soundboard volume (linear, 1 is as recorded), as its slider does: for the Channels page.</summary>
    public void SetVolume(double level) => _volume.Value = Math.Round(Math.Clamp(level, 0, 2) * 100);

    /// <summary>The engine (re)connected: it starts at full soundboard volume.</summary>
    public async Task EngineConnectedAsync() => await SendVolumeAsync();

    private async Task SendVolumeAsync()
    {
        if (_host.Engine is not { } engine || engine.Info.Capabilities?.Contains("soundboard.v1") != true) { return; }
        try { await engine.SetSoundVolumeAsync(_store.Volume, _host.Lifetime); }
        catch (Exception e) when (e is EngineException or IOException or OperationCanceledException or ObjectDisposedException) { }
    }

    /// <summary>Sounds for Ctrl+K.</summary>
    public IReadOnlyList<SoundClip> Clips => _store.Clips;

    public Task PlayFromPaletteAsync(SoundClip clip) => PlayAsync(clip);

    /// <summary>A global hotkey's pad: plays the sound with this id, if it is still there.</summary>
    public Task PlayByIdAsync(string id) => _store.Clips.FirstOrDefault(c => c.Id == id) is { } clip ? PlayAsync(clip) : Task.CompletedTask;

    /// <summary>Sounds were added, removed, renamed or moved: global hotkeys for pads follow.</summary>
    public event EventHandler? ClipsChanged;

    /// <summary>A pad's "Set a hotkey" item: the argument is the sound's id.</summary>
    public event EventHandler<string>? HotkeyRequested;

    public Task StopAllAsync() => StopAsync(null);

    public void PickFromPalette() => _ = PickAsync();

    /// <summary>Focus on the first pad, so the number keys work right away.</summary>
    public void FocusFirst()
    {
        if (_trim is not null) { return; }
        Control? first = _store.Clips.Count > 0 && _padById.TryGetValue(_store.Clips[0].Id, out var pad) ? pad.Main : _add;
        first?.Focus(FocusState.Programmatic);
    }

    private Border BuildViewSwitch()
    {
        var group = $"SoundboardView{Guid.NewGuid():N}";
        var row = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 2 };
        foreach (var mode in new[] { SoundboardViewMode.Small, SoundboardViewMode.Medium, SoundboardViewMode.Large, SoundboardViewMode.List })
        {
            object content = mode switch
            {
                SoundboardViewMode.List => new FontIcon { Glyph = "\uE8FD", FontSize = 13 },
                _ => new TextBlock { Text = mode.ToString()[..1], FontSize = 12, FontWeight = Microsoft.UI.Text.FontWeights.SemiBold, MinWidth = 13, TextAlignment = TextAlignment.Center },
            };
            var button = new RadioButton
            {
                GroupName = group, Content = content, IsChecked = mode == _mode,
                Style = TextStyles.Get("CompactSegmentStyle"), Padding = new(8, 5, 8, 5),
            };
            var title = SoundboardViews.Title(mode);
            AutomationProperties.SetName(button, title);
            ToolTipService.SetToolTip(button, mode switch
            {
                SoundboardViewMode.List => "List: one sound per row",
                _ => $"{title} (Ctrl+Plus and Ctrl+Minus resize)",
            });
            button.Checked += (_, _) => { if (!_settingView) { SetMode(mode); } };
            _viewButtons[mode] = button;
            row.Children.Add(button);
        }
        var track = new Border
        {
            Padding = new(2), CornerRadius = new(8), VerticalAlignment = VerticalAlignment.Center,
            Background = (Brush)Application.Current.Resources["SegmentTrackBrush"], Child = row,
        };
        AutomationProperties.SetName(track, "Soundboard view");
        return track;
    }

    private void SetMode(SoundboardViewMode mode)
    {
        if (mode == _mode) { return; }
        _mode = mode;
        _settingView = true;
        try { foreach (var (key, button) in _viewButtons) { button.IsChecked = key == mode; } }
        finally { _settingView = false; }
        ViewModeChanged?.Invoke(this, mode);
        if (_trim is not null) { return; }
        Render(keepFocus: true);
        if (_store.Clips.Count > 0) { Motion.Enter(_pads, dy: 4, duration: Motion.Fast, fromScale: 0.99f); }
    }

    private void Render(bool keepFocus = false)
    {
        var focusedId = keepFocus ? FocusedPad()?.Sound.Id : null;
        _trim?.StopPreview();
        _trim = null;
        _padById.Clear();
        ClipsChanged?.Invoke(this, EventArgs.Empty);
        var clips = _store.Clips;
        ShowCount();
        _toolbar.Visibility = clips.Count > 0 || _importing > 0 ? Visibility.Visible : Visibility.Collapsed;
        UpdateSortButton();
        _pads.Children.Clear();
        if (clips.Count == 0)
        {
            var add = new Button { Content = MixerPages.Label("\uE710", "Add sounds"), Style = TextStyles.Get("AccentButtonStyle"), CornerRadius = new(8) };
            AutomationProperties.SetName(add, "Add sounds");
            AutomationProperties.SetAutomationId(add, "AddFirstSound");
            add.Click += async (_, _) => await PickAsync();
            var empty = MixerPages.Empty("\uE8D6", "Play sounds into your mic",
                "Drop audio files or videos here (yap keeps just the sound), or add them from your PC. Then drop a picture on a pad to give it a face. Click a pad or press 1 to 9 to play it to everyone who hears your mic.", add);
            var kinds = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6, HorizontalAlignment = HorizontalAlignment.Center };
            foreach (var (glyph, text) in new[] { ("\uE8D6", "Audio"), ("\uE714", "Video"), ("\uE8B9", "Pictures") })
            {
                kinds.Children.Add(new Border
                {
                    CornerRadius = new(10), Padding = new(8, 3, 10, 4),
                    Background = SoundPad.ThemeBrush("SegmentTrackBrush", ActualTheme),
                    Child = new StackPanel
                    {
                        Orientation = Orientation.Horizontal, Spacing = 6,
                        Children =
                        {
                            new FontIcon { Glyph = glyph, FontSize = 12, Style = TextStyles.Get("TertiaryIconStyle") },
                            TextStyles.Text(text, TextStyles.SecondaryCaption),
                        },
                    },
                });
            }
            empty.Children.Insert(empty.Children.Count - 1, kinds);
            // Keep the first action visible above the fold at 150% scale.
            var compact = false;
            void FitEmpty()
            {
                if (_card.Child is not ScrollViewer view) { return; }
                var shortView = view.ActualHeight is > 0 and < 300;
                if (compact == shortView) { return; }
                compact = shortView;
                empty.Children.Remove(add);
                empty.Children.Insert(compact ? 0 : empty.Children.Count, add);
                add.Margin = compact ? new(0) : new(0, 8, 0, 0);
                kinds.Visibility = compact ? Visibility.Collapsed : Visibility.Visible;
            }
            var scroll = new ScrollViewer
            {
                Content = empty, VerticalContentAlignment = VerticalAlignment.Center,
                HorizontalScrollMode = ScrollMode.Disabled, VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
            };
            scroll.SizeChanged += (_, _) => FitEmpty();
            _card.Child = scroll;
            return;
        }
        _pads.Mode = _mode;
        var highContrast = false;
        try { highContrast = new Windows.UI.ViewManagement.AccessibilitySettings().HighContrast; }
        catch (System.Runtime.InteropServices.COMException) { }
        for (var i = 0; i < clips.Count; i++) { _pads.Add(BuildPad(clips[i], i, clips.Count, highContrast)); }
        _card.Child = _padScroll;
        ApplyPlaying();
        if (focusedId is not null && _padById.TryGetValue(focusedId, out var again))
        {
            Motion.WhenLoaded(again.Main, () => again.Main.Focus(FocusState.Keyboard));
        }
    }

    private static int BandFor(double width) => width < 380 ? 0 : width < 480 ? 1 : width < 600 ? 2 : width < 760 ? 3 : 4;

    private bool CanSortByColor => _store.Clips.Count > 1 && _store.Clips.Any(c => c.Color is not null);

    private void ApplyToolbarBand(int band)
    {
        if (band == _toolbarBand) { return; }
        _toolbarBand = band;
        _volume.Width = band == 0 ? 72 : band < 3 ? 84 : band == 3 ? 96 : 120;
        _volumeText.Visibility = band == 0 ? Visibility.Collapsed : Visibility.Visible;
        _count.Visibility = band <= 1 ? Visibility.Collapsed : Visibility.Visible;
        _volumeGroup.Visibility = band == 0 ? Visibility.Collapsed : Visibility.Visible;
        _sortByColor.Content = band < 4 ? new FontIcon { Glyph = "\uE8CB", FontSize = 14 } : MixerPages.Label("\uE8CB", "Sort by color");
        _stopAll.Content = band < 3 ? new FontIcon { Glyph = "\uE71A", FontSize = 14 } : MixerPages.Label("\uE71A", "Stop all");
        _add.Content = band < 3 ? new FontIcon { Glyph = "\uE710", FontSize = 14 } : MixerPages.Label("\uE710", "Add sounds");
        UpdateSortButton();
    }

    private void UpdateSortButton()
    {
        var band = _toolbarBand >= 0 ? _toolbarBand : (ActualWidth > 0 ? BandFor(ActualWidth) : 4);
        _sortByColor.Visibility = CanSortByColor && band >= 2 ? Visibility.Visible : Visibility.Collapsed;
    }

    private void SortByColor()
    {
        if (!_store.SortByColor())
        {
            _host.ShowMessage("Pads are already grouped by color.");
            return;
        }
        Render(keepFocus: true);
        _host.ShowMessage("Sorted pads by color. Keys 1 to 9 follow the new order.");
    }

    private void ShowCount()
    {
        var clips = _store.Clips.Count;
        var text = clips == 1 ? "1 sound" : $"{clips} sounds";
        var pictures = _store.Clips.Count(c => c.Image is not null);
        var colored = _store.Clips.Count(c => c.Color is not null);
        if (_importStatus is not null) { text = _importStatus; }
        else if (clips >= SoundboardStore.MaxSounds) { text += " (full)"; }
        _count.Text = text;
        if (_importStatus is not null || clips == 0) { ToolTipService.SetToolTip(_count, null); return; }
        var details = new List<string> { $"{clips} of {SoundboardStore.MaxSounds} sounds" };
        if (pictures > 0) { details.Add($"{pictures} with a picture"); }
        if (colored > 0) { details.Add($"{colored} colored"); }
        ToolTipService.SetToolTip(_count, string.Join(", ", details));
    }

    private SoundPad BuildPad(SoundClip clip, int index, int count, bool highContrast)
    {
        var pad = new SoundPad(clip, index, _mode, HotkeyFor?.Invoke(clip.Id), ActualTheme, highContrast);
        pad.SetCount(count);
        pad.Main.Click += async (_, _) => await PlayAsync(pad.Sound);
        // Built when it opens, so its items match the pad's place now.
        var menu = new MenuFlyout();
        menu.Opening += (_, _) => FillMenu(menu, pad);
        pad.More.Flyout = menu;
        pad.Main.ContextFlyout = menu;
        pad.AllowDrop = true;
        pad.DragEnter += async (_, e) => await ClassifyDropAsync(e, pad);
        pad.DragOver += (_, e) =>
        {
            if (!e.DataView.Contains(StandardDataFormats.StorageItems)) { return; }
            e.Handled = true;
            var kind = _dropTarget == pad.Sound.Id ? _dropKind : DropKind.None;
            e.AcceptedOperation = kind is DropKind.Picture or DropKind.Sounds ? DataPackageOperation.Copy : DataPackageOperation.None;
            e.DragUIOverride.Caption = kind switch
            {
                DropKind.Picture => $"Put on {pad.Sound.Name}",
                DropKind.Sounds => "Add to the soundboard",
                DropKind.PicturesOnly => "Drop one picture on a pad",
                _ => string.Empty,
            };
        };
        pad.Drop += async (_, e) =>
        {
            if (!e.DataView.Contains(StandardDataFormats.StorageItems)) { return; }
            e.Handled = true;
            var paths = await DroppedPathsAsync(e.DataView);
            if (paths.Count == 1 && SoundboardStore.IsImage(paths[0])) { await ApplyPictureAsync(pad.Sound.Id, paths[0]); return; }
            var sounds = paths.Where(path => !SoundboardStore.IsImage(path)).ToArray();
            if (sounds.Length == 0) { _host.ShowMessage("Drop one picture on a pad to put it on that sound."); return; }
            await ImportAsync(sounds);
        };
        _padById[clip.Id] = pad;
        LoadPicture(pad);
        return pad;
    }

    private void FillMenu(MenuFlyout menu, SoundPad pad)
    {
        var clip = pad.Sound;
        var index = IndexOf(pad);
        var count = _store.Clips.Count;
        menu.Items.Clear();
        var play = new MenuFlyoutItem { Text = "Play", Icon = new FontIcon { Glyph = "\uE768" } };
        play.Click += async (_, _) => await PlayAsync(clip);
        var trim = new MenuFlyoutItem { Text = "Trim, rename and volume…", Icon = new FontIcon { Glyph = "\uE70F" } };
        trim.Click += (_, _) => OpenTrim(clip);
        var hotkey = new MenuFlyoutItem { Text = "Set a hotkey…", Icon = new FontIcon { Glyph = "\uE765" } };
        ToolTipService.SetToolTip(hotkey, "Play this sound with a key, from any app");
        hotkey.Click += (_, _) => HotkeyRequested?.Invoke(this, clip.Id);
        var picture = new MenuFlyoutItem { Text = clip.Image is null ? "Set picture…" : "Change picture…", Icon = new FontIcon { Glyph = "\uE8B9" } };
        ToolTipService.SetToolTip(picture, "PNG, JPEG, GIF, WebP or BMP. You can also drop one on the pad.");
        picture.Click += async (_, _) => await PickPictureAsync(clip.Id);
        var noPicture = new MenuFlyoutItem { Text = "Remove picture", Icon = new FontIcon { Glyph = "\uE711" } };
        noPicture.Click += (_, _) =>
        {
            if (_store.RemoveImage(clip.Id) is null) { return; }
            ForgetPicture(clip.Image);
            Render(keepFocus: true);
        };
        MenuFlyoutItem MoveItem(string text, string glyph, int to, string? keys)
        {
            var item = new MenuFlyoutItem { Text = text, Icon = new FontIcon { Glyph = glyph }, IsEnabled = to != index };
            if (keys is not null) { item.KeyboardAcceleratorTextOverride = keys; }
            item.Click += (_, _) => MovePad(pad, to);
            return item;
        }
        var list = _mode == SoundboardViewMode.List && _pads.Columns == 1;
        var remove = new MenuFlyoutItem { Text = "Remove", Icon = new FontIcon { Glyph = "\uE74D" } };
        remove.Click += async (_, _) =>
        {
            await StopAsync(clip.Id);
            _store.Remove(clip.Id);
            ForgetPicture(clip.Image);
            Render();
            _host.ShowMessage($"Removed {clip.Name} from the soundboard.");
        };
        menu.Items.Add(play);
        menu.Items.Add(trim);
        menu.Items.Add(hotkey);
        menu.Items.Add(new MenuFlyoutSeparator());
        menu.Items.Add(ColorMenu(clip));
        menu.Items.Add(picture);
        if (clip.Image is not null) { menu.Items.Add(noPicture); }
        menu.Items.Add(new MenuFlyoutSeparator());
        var sort = new MenuFlyoutItem
        {
            Text = "Sort all by color", Icon = new FontIcon { Glyph = "\uE8CB" },
            IsEnabled = CanSortByColor,
        };
        ToolTipService.SetToolTip(sort, "Group matching pads, with uncolored pads last. Keys 1 to 9 follow the new order.");
        sort.Click += (_, _) => SortByColor();
        menu.Items.Add(sort);
        menu.Items.Add(MoveItem("Move to start", "\uE892", 0, null));
        menu.Items.Add(MoveItem(list ? "Move up" : "Move left", list ? "\uE70E" : "\uE76B", Math.Max(0, index - 1), list ? "Ctrl+Shift+Up" : "Ctrl+Shift+Left"));
        menu.Items.Add(MoveItem(list ? "Move down" : "Move right", list ? "\uE70D" : "\uE76C", Math.Min(count - 1, index + 1), list ? "Ctrl+Shift+Down" : "Ctrl+Shift+Right"));
        menu.Items.Add(MoveItem("Move to end", "\uE893", count - 1, null));
        menu.Items.Add(new MenuFlyoutSeparator());
        menu.Items.Add(remove);
    }

    private MenuFlyoutSubItem ColorMenu(SoundClip clip)
    {
        var menu = new MenuFlyoutSubItem { Text = "Pad color", Icon = new FontIcon { Glyph = "\uE790" } };
        var group = $"PadColor{clip.Id}";
        var uiFont = (FontFamily)Application.Current.Resources["ContentControlThemeFontFamily"];
        var light = ActualTheme == ElementTheme.Light;
        foreach (var color in PadColor.Palette)
        {
            var item = new RadioMenuFlyoutItem
            {
                Text = color.Name, GroupName = group, IsChecked = clip.Color == color.Name,
                Icon = new FontIcon { FontFamily = uiFont, Glyph = "\u25CF", Foreground = new SolidColorBrush(SoundPad.Rgb(light ? color.Fill : color.Swatch)) },
            };
            item.Click += (_, _) =>
            {
                if (_store.SetColor(clip.Id, color.Name) is not null && clip.Color != color.Name) { Render(keepFocus: true); }
            };
            menu.Items.Add(item);
        }
        menu.Items.Add(new MenuFlyoutSeparator());
        var clear = new MenuFlyoutItem
        {
            Text = "Clear color", Icon = new FontIcon { Glyph = "\uE711" },
            IsEnabled = clip.Color is not null,
        };
        clear.Click += (_, _) =>
        {
            if (_store.SetColor(clip.Id, null) is not null && clip.Color is not null) { Render(keepFocus: true); }
        };
        menu.Items.Add(clear);
        return menu;
    }

    private int IndexOf(SoundPad pad) => _pads.Children.IndexOf(pad);

    private SoundPad? FocusedPad()
    {
        if (XamlRoot is null) { return null; }
        for (var node = FocusManager.GetFocusedElement(XamlRoot) as DependencyObject; node is not null; node = VisualTreeHelper.GetParent(node))
        {
            if (node is SoundPad pad) { return pad; }
            if (ReferenceEquals(node, this)) { break; }
        }
        return null;
    }

    private void MovePad(SoundPad pad, int to)
    {
        var hadFocus = FocusedPad() == pad;
        _pads.Move(pad, to);
        if (hadFocus) { pad.Main.Focus(FocusState.Keyboard); }
        pad.StartBringIntoView(new BringIntoViewOptions { AnimationDesired = Motion.Enabled });
    }

    /// <summary>A pad was dragged or moved by key: keep the order and renumber the pads.</summary>
    private void OnPadMoved(SoundPad pad, int from, int to)
    {
        _store.Move(pad.Sound.Id, to);
        var index = 0;
        foreach (var each in _pads.Pads) { each.SetIndex(index++, HotkeyFor?.Invoke(each.Sound.Id)); }
        ClipsChanged?.Invoke(this, EventArgs.Empty);
        if (FrameworkElementAutomationPeer.FromElement(pad.Main) is { } peer)
        {
            peer.RaiseNotificationEvent(AutomationNotificationKind.ActionCompleted, AutomationNotificationProcessing.ImportantMostRecent,
                $"Moved {pad.Sound.Name} to {to + 1} of {_store.Clips.Count}", "SoundMoved");
        }
    }

    // Pictures --------------------------------------------------------------

    private int PictureWidth => _mode switch
    {
        SoundboardViewMode.List => 96,
        SoundboardViewMode.Small => 320,
        SoundboardViewMode.Large => 640,
        _ => 480,
    };

    private void LoadPicture(SoundPad pad)
    {
        if (_store.ImagePathOf(pad.Sound) is not { } path) { return; }
        var key = $"{pad.Sound.Image}|{PictureWidth}";
        if (_pictures.TryGetValue(key, out var cached)) { pad.SetPicture(cached); return; }
        var width = PictureWidth;
        _ = Load();

        async Task Load()
        {
            if (await DecodeAsync(path, width) is not { } source) { return; }
            _pictures[key] = source;
            if (_padById.TryGetValue(pad.Sound.Id, out var current) && ReferenceEquals(current, pad)) { pad.SetPicture(source); }
        }
    }

    private void ForgetPicture(string? image)
    {
        if (image is null) { return; }
        foreach (var key in _pictures.Keys.Where(k => k.StartsWith(image + "|", StringComparison.Ordinal)).ToArray()) { _pictures.Remove(key); }
    }

    /// <summary>Decodes a picture at about the size it shows; a GIF stays on its first frame. Null when Windows can't read it.</summary>
    private static async Task<ImageSource?> DecodeAsync(string path, int width)
    {
        try
        {
            var bitmap = new BitmapImage { DecodePixelType = DecodePixelType.Logical, DecodePixelWidth = width, AutoPlay = false };
            await using var stream = File.OpenRead(path);
            await bitmap.SetSourceAsync(stream.AsRandomAccessStream());
            return bitmap.PixelWidth > 0 ? bitmap : null;
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or System.Runtime.InteropServices.COMException or ArgumentException) { return null; }
    }

    private async Task PickPictureAsync(string id)
    {
        var picker = new Windows.Storage.Pickers.FileOpenPicker
        {
            SuggestedStartLocation = Windows.Storage.Pickers.PickerLocationId.PicturesLibrary,
            ViewMode = Windows.Storage.Pickers.PickerViewMode.Thumbnail,
        };
        foreach (var extension in SoundboardStore.ImageExtensions) { picker.FileTypeFilter.Add(extension); }
        WinRT.Interop.InitializeWithWindow.Initialize(picker, _host.WindowHandle);
        Windows.Storage.StorageFile? file;
        try { file = await picker.PickSingleFileAsync(); }
        catch (Exception e) when (e is System.Runtime.InteropServices.COMException or UnauthorizedAccessException) { _host.ShowMessage("Couldn't open the file picker."); return; }
        if (file is { Path.Length: > 0 }) { await ApplyPictureAsync(id, file.Path); }
    }

    private async Task ApplyPictureAsync(string id, string path)
    {
        var name = Path.GetFileName(path);
        if (!SoundboardStore.IsImage(path)) { _host.ShowMessage($"{name} isn't a picture yap shows (PNG, JPEG, GIF, WebP or BMP)."); return; }
        // Check Windows can show it before it is copied in.
        if (await DecodeAsync(path, 32) is null) { _host.ShowMessage($"Windows can't show {name}."); return; }
        var previous = _store.Clips.FirstOrDefault(c => c.Id == id)?.Image;
        SoundClip? updated;
        try { updated = _store.SetImage(id, path); }
        catch (Exception e) when (e is InvalidOperationException or IOException or UnauthorizedAccessException) { _host.ShowMessage(e.Message); return; }
        if (updated is null) { return; }
        ForgetPicture(previous);
        Render(keepFocus: true);
        _host.ShowMessage($"Put {name} on {updated.Name}.");
    }

    // Dropping files ----------------------------------------------------------

    private static async Task<IReadOnlyList<string>> DroppedPathsAsync(DataPackageView view)
    {
        try
        {
            var items = await view.GetStorageItemsAsync();
            return items.OfType<Windows.Storage.StorageFile>().Select(file => file.Path).Where(path => path.Length > 0).ToArray();
        }
        catch (Exception e) when (e is System.Runtime.InteropServices.COMException or UnauthorizedAccessException) { return []; }
    }

    /// <summary>Works out once, as a drag comes in, what dropping it would do: a picture for a pad, sounds to add, or nothing.</summary>
    private async Task ClassifyDropAsync(DragEventArgs e, SoundPad? pad)
    {
        if (!e.DataView.Contains(StandardDataFormats.StorageItems)) { return; }
        if (pad is not null) { e.Handled = true; }
        var deferral = e.GetDeferral();
        try
        {
            var paths = await DroppedPathsAsync(e.DataView);
            var pictures = paths.Count(SoundboardStore.IsImage);
            _dropTarget = pad?.Sound.Id;
            _dropKind = paths.Count == 0 ? DropKind.None
                : pad is not null && paths.Count == 1 && pictures == 1 ? DropKind.Picture
                : pictures == paths.Count ? DropKind.PicturesOnly
                : DropKind.Sounds;
            e.AcceptedOperation = _dropKind is DropKind.Picture or DropKind.Sounds ? DataPackageOperation.Copy : DataPackageOperation.None;
        }
        finally { deferral.Complete(); }
    }

    // Playing -----------------------------------------------------------------

    internal static double Decibels(double gain) => 20 * Math.Log10(Math.Max(gain, 1e-4));

    /// <summary>m:ss.t, or s.t s under a minute.</summary>
    internal static string Time(double ms)
    {
        ms = Math.Max(0, ms);
        var seconds = ms / 1000;
        return seconds < 60 ? $"{seconds:0.0} s" : $"{(int)(seconds / 60)}:{seconds % 60:00.0}";
    }

    private async Task PlayAsync(SoundClip clip)
    {
        if (_host.Engine is not { } engine) { _host.ShowMessage("Connect to the audio engine to play sounds."); return; }
        if (engine.Info.Capabilities?.Contains("soundboard.v1") != true) { _host.ShowMessage("This audio engine has no soundboard. Restart yap to update it."); return; }
        try
        {
            var state = await engine.PlaySoundAsync(clip.Id, _store.PathOf(clip), clip.PlayStartMs, clip.PlayEndMs, clip.Volume, _host.Lifetime);
            ShowPlaying(state);
            _poll.Start();
        }
        catch (EngineException error) { _host.ShowMessage(Sentence(error.Message)); }
        catch (Exception error) when (error is IOException or OperationCanceledException or ObjectDisposedException) { _host.ShowMessage("The audio engine did not answer. Try again."); }
    }

    private static string Sentence(string text) =>
        text.Length == 0 ? text : char.ToUpperInvariant(text[0]) + text[1..] + (text.EndsWith('.') ? string.Empty : ".");

    private async Task StopAsync(string? id)
    {
        if (_host.Engine is not { } engine || engine.Info.Capabilities?.Contains("soundboard.v1") != true) { return; }
        try { ShowPlaying(await engine.StopSoundsAsync(id, _host.Lifetime)); }
        catch (Exception e) when (e is EngineException or IOException or OperationCanceledException or ObjectDisposedException) { }
    }

    private async Task PollAsync()
    {
        if (_host.Engine is not { } engine) { _poll.Stop(); ShowPlaying(null); return; }
        try { ShowPlaying(await engine.GetSoundsAsync(_host.Lifetime)); }
        catch (Exception e) when (e is EngineException or IOException or OperationCanceledException or ObjectDisposedException) { _poll.Stop(); }
    }

    private void ShowPlaying(SoundboardState? state)
    {
        _playing.Clear();
        foreach (var playing in state?.Playing ?? []) { _playing[playing.Id] = playing.Progress; }
        ApplyPlaying();
        if (_playing.Count == 0) { _poll.Stop(); }
    }

    private void ApplyPlaying()
    {
        foreach (var pad in _padById.Values)
        {
            var now = _playing.TryGetValue(pad.Sound.Id, out var progress);
            pad.SetPlaying(now, progress);
        }
    }

    // Adding sounds -----------------------------------------------------------

    private async Task PickAsync()
    {
        var picker = new Windows.Storage.Pickers.FileOpenPicker
        {
            SuggestedStartLocation = Windows.Storage.Pickers.PickerLocationId.MusicLibrary,
            ViewMode = Windows.Storage.Pickers.PickerViewMode.List,
        };
        foreach (var extension in SoundboardStore.Extensions) { picker.FileTypeFilter.Add(extension); }
        WinRT.Interop.InitializeWithWindow.Initialize(picker, _host.WindowHandle);
        IReadOnlyList<Windows.Storage.StorageFile> files;
        try { files = await picker.PickMultipleFilesAsync(); }
        catch (Exception e) when (e is System.Runtime.InteropServices.COMException or UnauthorizedAccessException) { _host.ShowMessage("Couldn't open the file picker."); return; }
        if (files is { Count: > 0 }) { await ImportAsync(files.Select(file => file.Path).Where(path => path.Length > 0).ToArray()); }
    }

    private async Task ImportAsync(IReadOnlyList<string> paths)
    {
        if (paths.Count == 0) { return; }
        _importing += paths.Count;
        _toolbar.Visibility = Visibility.Visible;
        _importProgress.Visibility = Visibility.Visible;
        _importProgress.Value = 0;
        var added = 0;
        var done = 0;
        string? problem = null;
        foreach (var path in paths)
        {
            var name = Path.GetFileName(path);
            var verb = SoundboardStore.IsVideo(path) ? "Taking the sound from" : "Adding";
            var prefix = paths.Count > 1 ? $"{verb} {name} ({done + 1} of {paths.Count})" : $"{verb} {name}";
            ShowImport(prefix, done, paths.Count, 0);
            var progress = new Progress<double>(part => ShowImport(prefix, done, paths.Count, part));
            try { await _store.ImportAsync(path, progress, _host.Lifetime); added++; }
            catch (OperationCanceledException) { break; }
            catch (Exception error) when (error is InvalidOperationException or IOException or UnauthorizedAccessException or System.Runtime.InteropServices.COMException)
            {
                problem ??= error.Message;
            }
            finally { _importing--; done++; }
        }
        _importStatus = null;
        _importProgress.Visibility = _importing > 0 ? Visibility.Visible : Visibility.Collapsed;
        Render();
        _host.ShowMessage(problem is not null
            ? added > 0 ? $"Added {added} of {paths.Count} sounds. {problem}" : problem
            : added == 1 ? "Added a sound. Click its pad to play it." : $"Added {added} sounds.");
    }

    private void ShowImport(string prefix, int done, int total, double part)
    {
        _importStatus = part > 0.005 && part < 1 ? $"{prefix}… {part:0%}" : $"{prefix}…";
        _importProgress.Value = Math.Clamp((done + part) / Math.Max(1, total), 0, 1);
        ShowCount();
    }

    private void OpenTrim(SoundClip clip)
    {
        var wave = WaveFile.Read(_store.PathOf(clip));
        if (wave is null) { _host.ShowMessage($"Couldn't read {clip.Name}."); return; }
        _poll.Stop();
        _trim = new TrimEditor(clip, wave, _store.PathOf(clip), done =>
        {
            if (done is not null) { _store.Update(done); }
            Render();
        }, () =>
        {
            _store.Remove(clip.Id);
            ForgetPicture(clip.Image);
            Render();
            _host.ShowMessage($"Removed {clip.Name} from the soundboard.");
        });
        _card.Child = _trim;
    }

    /// <summary>
    /// Trims, renames and sets the volume of one sound. The preview plays on
    /// this computer's speakers only, not into the mic.
    /// </summary>
    private sealed class TrimEditor : Grid
    {
        private SoundClip _clip;
        private readonly float[] _peaks;
        private readonly Grid _wave = new() { Height = 148, CornerRadius = new(10) };
        private readonly Canvas _canvas = new();
        private readonly Shapes.Path _bars = new();
        private readonly Shapes.Rectangle _shadeStart = new(), _shadeEnd = new(), _playhead = new() { Width = 2, Visibility = Visibility.Collapsed };
        private readonly Border _startHandle = Handle(), _endHandle = Handle();
        private readonly TextBlock _times = TextStyles.Text("", TextStyles.SecondaryCaption);
        private readonly TextBox _name = new() { MaxLength = 48, Header = "Name" };
        private readonly Slider _gain = new() { Minimum = -24, Maximum = 12, StepFrequency = 0.5, SmallChange = 0.5, LargeChange = 3, IsThumbToolTipEnabled = false, Header = "Volume" };
        private readonly TextBlock _gainText = TextStyles.Text("", TextStyles.SecondaryCaption);
        private readonly Button _preview = new() { CornerRadius = new(8) };
        private readonly string _path;
        private readonly Action<SoundClip?> _close;
        private Windows.Media.Playback.MediaPlayer? _player;
        private readonly DispatcherTimer _previewTimer = new() { Interval = TimeSpan.FromMilliseconds(30) };
        private Border? _dragging;

        public TrimEditor(SoundClip clip, WaveFile wave, string path, Action<SoundClip?> close, Action remove)
        {
            _clip = clip;
            _path = path;
            _close = close;
            _peaks = wave.Peaks(480);
            RowSpacing = 16;
            for (var i = 0; i < 5; i++) { RowDefinitions.Add(new() { Height = GridLength.Auto }); }

            var back = new Button { Style = TextStyles.Get("QuietButtonStyle"), Width = 32, Height = 32, Content = new FontIcon { Glyph = "", FontSize = 14 } };
            AutomationProperties.SetName(back, "Back to the soundboard");
            back.Click += (_, _) => Finish();
            var title = TextStyles.Text($"Edit {clip.Name}", TextStyles.BodyStrong);
            title.VerticalAlignment = VerticalAlignment.Center;
            var top = new Grid { ColumnSpacing = 8 };
            top.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            top.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            top.Children.Add(back);
            top.Children.Add(title); Grid.SetColumn(title, 1);
            Children.Add(top);

            _name.Text = clip.Name;
            _gain.Value = Math.Round(Decibels(clip.Volume) * 2) / 2;
            _gainText.Text = $"{_gain.Value:+0.#;-0.#;0} dB";
            _gainText.VerticalAlignment = VerticalAlignment.Bottom;
            _gainText.Margin = new(0, 0, 0, 8);
            _gainText.Width = 48;
            _gain.ValueChanged += (_, e) => { _gainText.Text = $"{e.NewValue:+0.#;-0.#;0} dB"; if (_player is { } player) { player.Volume = Math.Min(1, Math.Pow(10, e.NewValue / 20)); } };
            _gain.DoubleTapped += (_, _) => _gain.Value = 0;
            var fields = new Grid { ColumnSpacing = 16 };
            fields.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            fields.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star), MaxWidth = 280 });
            fields.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            fields.Children.Add(_name);
            fields.Children.Add(_gain); Grid.SetColumn(_gain, 1);
            fields.Children.Add(_gainText); Grid.SetColumn(_gainText, 2);
            Children.Add(fields); SetRow(fields, 1);

            // The waveform: the trimmed-off ends shaded, a handle at each end of what plays.
            _wave.Background = (Brush)Application.Current.Resources["SegmentTrackBrush"];
            _bars.Fill = (Brush)Application.Current.Resources["AccentFillColorDefaultBrush"];
            var shade = new SolidColorBrush(Windows.UI.Color.FromArgb(150, 0, 0, 0));
            _shadeStart.Fill = _shadeEnd.Fill = shade;
            _playhead.Fill = (Brush)Application.Current.Resources["TextFillColorPrimaryBrush"];
            _canvas.Children.Add(_bars);
            _canvas.Children.Add(_shadeStart);
            _canvas.Children.Add(_shadeEnd);
            _canvas.Children.Add(_playhead);
            _canvas.Children.Add(_startHandle);
            _canvas.Children.Add(_endHandle);
            _wave.Children.Add(_canvas);
            _wave.SizeChanged += (_, _) => Draw();
            _wave.PointerPressed += OnWavePressed;
            _wave.PointerMoved += OnWaveMoved;
            _wave.PointerReleased += OnWaveReleased;
            _wave.PointerCaptureLost += (_, _) => _dragging = null;
            AutomationProperties.SetName(_wave, "Waveform. Drag the handles to trim.");
            ToolTipService.SetToolTip(_wave, "Drag the handles to choose what plays");
            Children.Add(_wave); SetRow(_wave, 2);

            var reset = new Button { Content = MixerPages.Label("", "Reset trim"), CornerRadius = new(8) };
            reset.Click += (_, _) => { _clip = _clip with { StartMs = 0, EndMs = null }; Draw(); };
            _preview.Content = MixerPages.Label("", "Preview");
            AutomationProperties.SetAutomationId(_preview, "TrimPreview");
            AutomationProperties.SetName(_preview, "Preview");
            ToolTipService.SetToolTip(_preview, "Hear what plays, on this computer only");
            _preview.Click += (_, _) => TogglePreview();
            _times.VerticalAlignment = VerticalAlignment.Center;
            var row = new Grid { ColumnSpacing = 8 };
            row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            row.Children.Add(_times);
            row.Children.Add(reset); Grid.SetColumn(reset, 1);
            row.Children.Add(_preview); Grid.SetColumn(_preview, 2);
            Children.Add(row); SetRow(row, 3);

            var removeButton = new Button { Content = MixerPages.Label("", "Remove"), CornerRadius = new(8) };
            removeButton.Click += (_, _) => { StopPreview(); remove(); };
            var done = new Button { Content = "Done", Style = TextStyles.Get("AccentButtonStyle"), CornerRadius = new(8), MinWidth = 96 };
            done.Click += (_, _) => Finish();
            var actions = new Grid { ColumnSpacing = 8, Margin = new(0, 8, 0, 0) };
            actions.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            actions.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            actions.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            actions.Children.Add(removeButton);
            actions.Children.Add(done); Grid.SetColumn(done, 2);
            Children.Add(actions); SetRow(actions, 4);
            _previewTimer.Tick += (_, _) => ShowPlayhead();
            Draw();
        }

        private static Border Handle()
        {
            var handle = new Border
            {
                Width = 12, CornerRadius = new(4),
                Background = (Brush)Application.Current.Resources["AccentFillColorDefaultBrush"],
                Child = new Border { Width = 2, Height = 18, CornerRadius = new(1), VerticalAlignment = VerticalAlignment.Center, HorizontalAlignment = HorizontalAlignment.Center, Background = new SolidColorBrush(Windows.UI.Color.FromArgb(160, 0, 0, 0)) },
            };
            return handle;
        }

        private double Width0 => Math.Max(1, _wave.ActualWidth);
        private double X(double ms) => ms / Math.Max(1, _clip.DurationMs) * Width0;
        private double Ms(double x) => Math.Clamp(x / Width0, 0, 1) * _clip.DurationMs;

        private void Draw()
        {
            var width = _wave.ActualWidth;
            var height = _wave.ActualHeight;
            if (width <= 0 || height <= 0) { ShowTimes(); return; }
            // Bars: one per 3 px, mirrored about the middle.
            var count = Math.Max(1, (int)(width / 3));
            var group = new GeometryGroup();
            for (var i = 0; i < count; i++)
            {
                var from = i * _peaks.Length / count;
                var to = Math.Max(from + 1, (i + 1) * _peaks.Length / count);
                var peak = 0f;
                for (var p = from; p < Math.Min(to, _peaks.Length); p++) { peak = Math.Max(peak, _peaks[p]); }
                var bar = Math.Max(1, peak * (height - 24));
                group.Children.Add(new RectangleGeometry { Rect = new(i * 3, (height - bar) / 2, 2, bar) });
            }
            _bars.Data = group;
            var start = X(_clip.PlayStartMs);
            var end = X(_clip.PlayEndMs);
            Place(_shadeStart, 0, start, height);
            Place(_shadeEnd, end, width - end, height);
            Place(_startHandle, Math.Clamp(start - 6, 0, width - 12), 12, height);
            Place(_endHandle, Math.Clamp(end - 6, 0, width - 12), 12, height);
            _playhead.Height = height;
            ShowTimes();
        }

        private static void Place(FrameworkElement element, double x, double width, double height)
        {
            Canvas.SetLeft(element, x);
            element.Width = Math.Max(0, width);
            element.Height = height;
        }

        private void ShowTimes() =>
            _times.Text = $"{Time(_clip.PlayStartMs)} to {Time(_clip.PlayEndMs)} · plays {Time(_clip.LengthMs)} of {Time(_clip.DurationMs)}";

        private void OnWavePressed(object sender, PointerRoutedEventArgs e)
        {
            var x = e.GetCurrentPoint(_wave).Position.X;
            // The nearer handle follows the pointer from where it is pressed.
            _dragging = Math.Abs(x - X(_clip.PlayStartMs)) <= Math.Abs(x - X(_clip.PlayEndMs)) ? _startHandle : _endHandle;
            _wave.CapturePointer(e.Pointer);
            Move(x);
            e.Handled = true;
        }

        private void OnWaveMoved(object sender, PointerRoutedEventArgs e)
        {
            if (_dragging is null) { return; }
            Move(e.GetCurrentPoint(_wave).Position.X);
            e.Handled = true;
        }

        private void OnWaveReleased(object sender, PointerRoutedEventArgs e)
        {
            _dragging = null;
            _wave.ReleasePointerCapture(e.Pointer);
        }

        private void Move(double x)
        {
            var ms = Ms(x);
            const double shortest = 50;
            if (_dragging == _startHandle) { _clip = _clip with { StartMs = Math.Min(ms, _clip.PlayEndMs - shortest) }; }
            else { _clip = _clip with { EndMs = Math.Max(ms, _clip.PlayStartMs + shortest) }; }
            if (_clip.EndMs >= _clip.DurationMs - 1) { _clip = _clip with { EndMs = null }; }
            if (_clip.StartMs < 1) { _clip = _clip with { StartMs = 0 }; }
            Draw();
        }

        private void TogglePreview()
        {
            if (_player is not null) { StopPreview(); return; }
            var player = new Windows.Media.Playback.MediaPlayer
            {
                Source = Windows.Media.Core.MediaSource.CreateFromUri(new Uri(_path)),
                Volume = Math.Min(1, Math.Pow(10, _gain.Value / 20)),
            };
            player.PlaybackSession.Position = TimeSpan.FromMilliseconds(_clip.PlayStartMs);
            player.Play();
            _player = player;
            _preview.Content = MixerPages.Label("", "Stop");
            AutomationProperties.SetName(_preview, "Stop preview");
            _playhead.Visibility = Visibility.Visible;
            _previewTimer.Start();
        }

        private void ShowPlayhead()
        {
            if (_player is not { } player) { return; }
            var ms = player.PlaybackSession.Position.TotalMilliseconds;
            if (ms >= _clip.PlayEndMs || player.PlaybackSession.PlaybackState == Windows.Media.Playback.MediaPlaybackState.Paused && ms > _clip.PlayStartMs + 100) { StopPreview(); return; }
            Canvas.SetLeft(_playhead, X(ms) - 1);
        }

        public void StopPreview()
        {
            _previewTimer.Stop();
            if (_player is { } player) { player.Pause(); player.Dispose(); }
            _player = null;
            _playhead.Visibility = Visibility.Collapsed;
            _preview.Content = MixerPages.Label("", "Preview");
            AutomationProperties.SetName(_preview, "Preview");
        }

        private void Finish()
        {
            StopPreview();
            var name = _name.Text.Trim();
            _close(_clip with { Name = name.Length == 0 ? _clip.Name : name, Volume = Math.Pow(10, _gain.Value / 20) });
        }
    }
}
