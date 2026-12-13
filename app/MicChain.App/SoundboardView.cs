using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Shapes = Microsoft.UI.Xaml.Shapes;
using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// The soundboard: a pad per sound that plays it into the mic (and the
/// monitor), number keys for the first nine, and a trim editor with the
/// sound's waveform. Sounds are added from a picker or dropped on the page.
/// </summary>
internal sealed class SoundboardView : UserControl
{
    private readonly IMixerHost _host;
    private readonly SoundboardStore _store;
    private readonly Border _card = TextStyles.Card();
    private readonly ItemsRepeater _pads = new()
    {
        Layout = new UniformGridLayout { MinItemWidth = 176, MinItemHeight = 96, MinRowSpacing = 12, MinColumnSpacing = 12, ItemsStretch = UniformGridLayoutItemsStretch.Fill },
    };
    private readonly ScrollViewer _padScroll;
    private readonly TextBlock _count = TextStyles.Text("", TextStyles.SecondaryCaption);
    private readonly Grid _toolbar = new() { ColumnSpacing = 8, Margin = new(0, 0, 0, 8) };
    private readonly Slider _volume = new() { Width = 120, Minimum = 0, Maximum = 200, StepFrequency = 1, SmallChange = 5, LargeChange = 10, IsThumbToolTipEnabled = false };
    private readonly TextBlock _volumeText = TextStyles.Text("100%", TextStyles.SecondaryCaption);
    private readonly Button _stopAll = new() { Height = 32, CornerRadius = new(8) };
    private readonly Button _add = new() { Height = 32, CornerRadius = new(8), Style = TextStyles.Get("AccentButtonStyle") };
    private readonly DispatcherTimer _poll = new() { Interval = TimeSpan.FromMilliseconds(80) };
    private readonly DispatcherTimer _volumeSend = new() { Interval = TimeSpan.FromMilliseconds(120) };
    private readonly Dictionary<string, Pad> _padById = [];
    private TrimEditor? _trim;
    private int _importing;

    private sealed class Pad
    {
        public required SoundClip Clip;
        public required Grid Root;
        public required Border Progress;
        public required FontIcon State;
        public required TextBlock Name;
        public required TextBlock Detail;
        public bool Playing;
    }

    public SoundboardView(IMixerHost host, SoundboardStore store)
    {
        _host = host;
        _store = store;
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        VerticalContentAlignment = VerticalAlignment.Stretch;

        _stopAll.Content = MixerPages.Label("", "Stop all");
        ToolTipService.SetToolTip(_stopAll, "Stop every sound (Esc)");
        _stopAll.Click += async (_, _) => await StopAsync(null);
        _add.Content = MixerPages.Label("", "Add sounds");
        ToolTipService.SetToolTip(_add, "Add MP3, WAV, M4A and other audio files");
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
        var volume = new StackPanel
        {
            Orientation = Orientation.Horizontal, Spacing = 8, Margin = new(0, 0, 8, 0),
            Children = { new FontIcon { Glyph = "", FontSize = 14, VerticalAlignment = VerticalAlignment.Center, Style = TextStyles.Get("TertiaryIconStyle") }, _volume, _volumeText },
        };
        _volume.VerticalAlignment = _volumeText.VerticalAlignment = VerticalAlignment.Center;
        _count.Margin = new(0, 4, 0, 0);
        _count.VerticalAlignment = VerticalAlignment.Center;
        _toolbar.ColumnDefinitions.Add(new());
        _toolbar.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        _toolbar.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        _toolbar.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        _toolbar.Children.Add(_count);
        _toolbar.Children.Add(volume); Grid.SetColumn(volume, 1);
        _toolbar.Children.Add(_stopAll); Grid.SetColumn(_stopAll, 2);
        _toolbar.Children.Add(_add); Grid.SetColumn(_add, 3);
        AutomationProperties.SetName(_add, "Add sounds");
        AutomationProperties.SetName(_stopAll, "Stop all sounds");
        int last = -1;
        SizeChanged += (_, e) =>
        {
            var band = e.NewSize.Width < 360 ? 0 : e.NewSize.Width < 550 ? 1 : 2;
            if (band == last) { return; }
            last = band;
            _volume.Width = band == 0 ? 80 : 120;
            _volumeText.Visibility = _count.Visibility = band == 0 ? Visibility.Collapsed : Visibility.Visible;
            _stopAll.Content = band < 2 ? new FontIcon { Glyph = "", FontSize = 14 } : MixerPages.Label("", "Stop all");
            _add.Content = band < 2 ? new FontIcon { Glyph = "", FontSize = 14 } : MixerPages.Label("", "Add sounds");
        };

        _padScroll = new ScrollViewer { Content = _pads, HorizontalScrollMode = ScrollMode.Disabled, VerticalScrollBarVisibility = ScrollBarVisibility.Auto, Padding = new(0, 0, 4, 0) };
        AutomationProperties.SetName(_pads, "Sounds");
        var root = new Grid();
        root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        root.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        root.Children.Add(_toolbar);
        root.Children.Add(_card); Grid.SetRow(_card, 1);
        Content = root;

        // Drop files anywhere on the page.
        AllowDrop = true;
        DragOver += (_, e) =>
        {
            if (!e.DataView.Contains(Windows.ApplicationModel.DataTransfer.StandardDataFormats.StorageItems)) { return; }
            e.AcceptedOperation = Windows.ApplicationModel.DataTransfer.DataPackageOperation.Copy;
            e.DragUIOverride.Caption = "Add to the soundboard";
        };
        Drop += async (_, e) =>
        {
            if (!e.DataView.Contains(Windows.ApplicationModel.DataTransfer.StandardDataFormats.StorageItems)) { return; }
            var items = await e.DataView.GetStorageItemsAsync();
            await ImportAsync(items.OfType<Windows.Storage.StorageFile>().Select(file => file.Path).Where(path => path.Length > 0).ToArray());
        };
        // 1 to 9 play the first nine pads; Esc stops everything.
        KeyDown += async (_, e) =>
        {
            if (_trim is not null || FocusManager.GetFocusedElement(XamlRoot) is TextBox) { return; }
            if (e.Key == Windows.System.VirtualKey.Escape && _padById.Values.Any(pad => pad.Playing)) { e.Handled = true; await StopAsync(null); return; }
            var number = e.Key switch
            {
                >= Windows.System.VirtualKey.Number1 and <= Windows.System.VirtualKey.Number9 => e.Key - Windows.System.VirtualKey.Number1,
                >= Windows.System.VirtualKey.NumberPad1 and <= Windows.System.VirtualKey.NumberPad9 => e.Key - Windows.System.VirtualKey.NumberPad1,
                _ => -1,
            };
            if (number >= 0 && number < _store.Clips.Count) { e.Handled = true; await PlayAsync(_store.Clips[number]); }
        };
        _poll.Tick += async (_, _) => await PollAsync();
        Unloaded += (_, _) => { _poll.Stop(); _trim?.StopPreview(); };
        Render();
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
        var first = _store.Clips.Count > 0 && _padById.TryGetValue(_store.Clips[0].Id, out var pad) ? pad.Root.Children[0] as Control : _add;
        first?.Focus(FocusState.Programmatic);
    }

    private void Render()
    {
        _trim?.StopPreview();
        _trim = null;
        _padById.Clear();
        ClipsChanged?.Invoke(this, EventArgs.Empty);
        var clips = _store.Clips;
        _count.Text = _importing > 0 ? $"Adding {_importing}…" : clips.Count == 1 ? "1 sound" : $"{clips.Count} sounds";
        _toolbar.Visibility = clips.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        if (clips.Count == 0)
        {
            var add = new Button { Content = MixerPages.Label("", "Add sounds"), Style = TextStyles.Get("AccentButtonStyle"), CornerRadius = new(8) };
            AutomationProperties.SetName(add, "Add sounds");
            AutomationProperties.SetAutomationId(add, "AddFirstSound");
            add.Click += async (_, _) => await PickAsync();
            var empty = MixerPages.Empty("", "Play sounds into your mic",
                "Add MP3, WAV, M4A and other audio files, or drop them here. Trim each one, then click a pad or press 1 to 9 to play it to everyone who hears your mic.", add);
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
        var tiles = new List<UIElement>();
        for (var i = 0; i < clips.Count; i++) { tiles.Add(BuildPad(clips[i], i)); }
        _pads.ItemsSource = tiles;
        _card.Child = _padScroll;
    }

    private Grid BuildPad(SoundClip clip, int index)
    {
        var name = TextStyles.Text(clip.Name, TextStyles.BodyStrong, wrap: true);
        name.MaxLines = 2;
        name.TextTrimming = TextTrimming.CharacterEllipsis;
        var detail = TextStyles.Text(Detail(clip), TextStyles.SecondaryCaption);
        var state = new FontIcon { Glyph = "", FontSize = 16, Style = TextStyles.Get("EffectIconStyle"), VerticalAlignment = VerticalAlignment.Center };
        // The name at the top (clear of the corner's menu button), the key, length and play state along the bottom.
        name.Margin = new(0, 0, 28, 0);
        var body = new Grid { RowSpacing = 8 };
        body.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        body.RowDefinitions.Add(new() { Height = GridLength.Auto });
        body.Children.Add(name);
        var bottom = new Grid { ColumnSpacing = 8 };
        bottom.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        bottom.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        bottom.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        if (index < 9)
        {
            var key = new Border
            {
                CornerRadius = new(4), Padding = new(5, 0, 5, 1), MinWidth = 18, VerticalAlignment = VerticalAlignment.Center,
                Background = (Brush)Application.Current.Resources["SegmentTrackBrush"],
                Child = new TextBlock { Text = (index + 1).ToString(), FontSize = 11, HorizontalAlignment = HorizontalAlignment.Center, Foreground = (Brush)Application.Current.Resources["TextFillColorSecondaryBrush"] },
            };
            ToolTipService.SetToolTip(key, $"Press {index + 1} to play");
            bottom.Children.Add(key);
        }
        detail.VerticalAlignment = VerticalAlignment.Center;
        bottom.Children.Add(detail); Grid.SetColumn(detail, 1);
        bottom.Children.Add(state); Grid.SetColumn(state, 2);
        body.Children.Add(bottom); Grid.SetRow(bottom, 1);

        var main = new Button
        {
            HorizontalAlignment = HorizontalAlignment.Stretch, VerticalAlignment = VerticalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Stretch, VerticalContentAlignment = VerticalAlignment.Stretch,
            Padding = new(14, 12, 12, 14), CornerRadius = new(12), Content = body,
        };
        AutomationProperties.SetName(main, $"Play {clip.Name}");
        ToolTipService.SetToolTip(main, $"Play {clip.Name}" + (index < 9 ? $" ({index + 1})" : string.Empty));
        main.Click += async (_, _) => await PlayAsync(clip);

        var more = new Button
        {
            Style = TextStyles.Get("QuietButtonStyle"), Width = 28, Height = 28, Margin = new(0, 6, 6, 0),
            HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = VerticalAlignment.Top,
            Content = new FontIcon { Glyph = "", FontSize = 14 },
        };
        AutomationProperties.SetName(more, $"More for {clip.Name}");
        ToolTipService.SetToolTip(more, "Trim, rename, volume and more");
        var menu = PadMenu(clip, index);
        more.Flyout = menu;
        main.ContextFlyout = menu;

        var progress = new Border
        {
            Height = 3, CornerRadius = new(2), Margin = new(14, 0, 14, 5), VerticalAlignment = VerticalAlignment.Bottom,
            Background = (Brush)Application.Current.Resources["AccentFillColorDefaultBrush"],
            RenderTransform = new ScaleTransform { ScaleX = 0 }, RenderTransformOrigin = new(0, 0.5), Opacity = 0, IsHitTestVisible = false,
        };
        var root = new Grid { Children = { main, more, progress } };
        _padById[clip.Id] = new Pad { Clip = clip, Root = root, Progress = progress, State = state, Name = name, Detail = detail };
        return root;
    }

    private MenuFlyout PadMenu(SoundClip clip, int index)
    {
        var menu = new MenuFlyout();
        var play = new MenuFlyoutItem { Text = "Play", Icon = new FontIcon { Glyph = "" } };
        play.Click += async (_, _) => await PlayAsync(clip);
        var trim = new MenuFlyoutItem { Text = "Trim, rename and volume…", Icon = new FontIcon { Glyph = "" } };
        trim.Click += (_, _) => OpenTrim(clip);
        var first = new MenuFlyoutItem { Text = "Move to start", Icon = new FontIcon { Glyph = "" }, IsEnabled = index > 0 };
        first.Click += (_, _) => { _store.Move(clip.Id, 0); Render(); };
        var earlier = new MenuFlyoutItem { Text = "Move earlier", Icon = new FontIcon { Glyph = "" }, IsEnabled = index > 0 };
        earlier.Click += (_, _) => { _store.Move(clip.Id, index - 1); Render(); };
        var later = new MenuFlyoutItem { Text = "Move later", Icon = new FontIcon { Glyph = "" }, IsEnabled = index < _store.Clips.Count - 1 };
        later.Click += (_, _) => { _store.Move(clip.Id, index + 1); Render(); };
        var hotkey = new MenuFlyoutItem { Text = "Set a hotkey…", Icon = new FontIcon { Glyph = "" } };
        ToolTipService.SetToolTip(hotkey, "Play this sound with a key, from any app");
        hotkey.Click += (_, _) => HotkeyRequested?.Invoke(this, clip.Id);
        var remove = new MenuFlyoutItem { Text = "Remove", Icon = new FontIcon { Glyph = "" } };
        remove.Click += async (_, _) =>
        {
            await StopAsync(clip.Id);
            _store.Remove(clip.Id);
            Render();
            _host.ShowMessage($"Removed {clip.Name} from the soundboard.");
        };
        menu.Items.Add(play);
        menu.Items.Add(trim);
        menu.Items.Add(hotkey);
        menu.Items.Add(new MenuFlyoutSeparator());
        menu.Items.Add(first);
        menu.Items.Add(earlier);
        menu.Items.Add(later);
        menu.Items.Add(new MenuFlyoutSeparator());
        menu.Items.Add(remove);
        return menu;
    }

    private static string Detail(SoundClip clip)
    {
        var text = Time(clip.LengthMs);
        if (clip.Trimmed) { text += " · trimmed"; }
        if (Math.Abs(clip.Volume - 1) > 0.001) { text += $" · {Decibels(clip.Volume):+0.#;-0.#;0} dB"; }
        return text;
    }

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
        var playing = state?.Playing.ToDictionary(p => p.Id, p => p.Progress) ?? [];
        foreach (var pad in _padById.Values)
        {
            var now = playing.TryGetValue(pad.Clip.Id, out var progress);
            if (pad.Progress.RenderTransform is ScaleTransform scale) { scale.ScaleX = now ? Math.Clamp(progress, 0, 1) : 0; }
            pad.Progress.Opacity = now ? 1 : 0;
            if (now != pad.Playing)
            {
                pad.Playing = now;
                pad.State.Glyph = now ? "" : "";
            }
        }
        if (playing.Count == 0) { _poll.Stop(); }
    }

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
        _count.Text = $"Adding {_importing}…";
        var added = 0;
        string? problem = null;
        foreach (var path in paths)
        {
            try { await _store.ImportAsync(path); added++; }
            catch (Exception error) when (error is InvalidOperationException or IOException or UnauthorizedAccessException or System.Runtime.InteropServices.COMException)
            {
                problem ??= error.Message;
            }
            finally { _importing--; }
        }
        Render();
        _host.ShowMessage(problem is not null
            ? added > 0 ? $"Added {added} of {paths.Count} sounds. {problem}" : problem
            : added == 1 ? "Added a sound. Click its pad to play it." : $"Added {added} sounds.");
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
