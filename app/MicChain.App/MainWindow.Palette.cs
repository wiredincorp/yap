using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace MicChain.App;

/// <summary>The Ctrl+K palette: what it lists, and what each row does.</summary>
public sealed partial class MainWindow
{
    private readonly CommandPalette _palette = new();

    private void SetUpPalette()
    {
        // Dim the XAML title bar too. Windows still owns dragging and the caption buttons.
        Grid.SetRow(_palette, 0);
        Grid.SetRowSpan(_palette, Root.RowDefinitions.Count);
        Canvas.SetZIndex(_palette, 101); // above notifications
        Root.Children.Add(_palette);
        // Native plugin editors are windows and would cover the palette.
        _palette.OpenChanged += (_, open) =>
        {
            EffectsEditor.SetOverlayOpen(open);
            QueueTitleBarRegions();
        };
        _palette.FocusFallback = SearchCommands;
        _palette.ResultTemplate = (DataTemplate)Root.Resources["PaletteRow"];
        var shortcut = new Microsoft.UI.Xaml.Input.KeyboardAccelerator
        { Key = Windows.System.VirtualKey.K, Modifiers = Windows.System.VirtualKeyModifiers.Control };
        shortcut.Invoked += (_, e) => { TogglePalette(); e.Handled = true; };
        Root.KeyboardAccelerators.Add(shortcut);
    }

    private void TogglePalette()
    {
        if (_palette.IsOpen) { _palette.Close(); return; }
        if (_closed || _guide.IsOpen) { return; }
        ClosePresets();
        _palette.Open(PaletteCommands());
        QueueTitleBarRegions();
    }

    /// <summary>Back to the mixer from Settings or the preset dialog, for commands that work there.</summary>
    private void ShowMixer()
    {
        ClosePresets();
        if (SettingsSurface.Visibility == Visibility.Visible) { OnSettingsClicked(this, new RoutedEventArgs()); }
    }

    private List<Command> PaletteCommands()
    {
        var commands = new List<Command>();
        var ready = _engine is not null && !_busy;
        var headphones = _page == MixerPage.Headphones;
        var editor = ActiveChainEditor;
        var channel = _page == MixerPage.Channels && _channelsView?.ShownEditor is not null;
        var chainPage = channel ? MixerPage.Channels : headphones ? MixerPage.Headphones : MixerPage.Effects;
        var excludeNoise = headphones || (channel && !editor.VoiceChain);
        var chainReady = ready && ChainControls.IsEnabled && editor.IsEnabled;

        // Keep destinations and primary audio controls ahead of long chains and plugin shelves.
        AddPageCommands(commands);
        commands.Add(new("Settings", "Customize yap", "\uE713", () => ShowSettingsTab(AppearanceTab), "Ctrl+,", "go to preferences"));

        if (ready)
        {
            var running = _state?.Settings.Enabled ?? false;
            if (PlayButton.IsEnabled)
            {
                commands.Add(running
                    ? new("Stop audio", "Audio", "\uE71A", () => OnStopClicked(this, new RoutedEventArgs()), Keywords: "off pause")
                    : new("Start audio", "Audio", "\uE768", () => OnStartClicked(this, new RoutedEventArgs()), Keywords: "play run on"));
            }
            if (MuteButton.IsEnabled)
            {
                var muted = MuteButton.IsChecked == true;
                commands.Add(new(muted ? "Unmute output" : "Mute output", "Audio", muted ? "\uE767" : "\uE74F", () =>
                {
                    MuteButton.IsChecked = !muted;
                    OnMuteClicked(this, new RoutedEventArgs());
                }, Keywords: "silence sound volume"));
            }
            if (MonitorButton.IsEnabled)
            {
                var monitoring = MonitorButton.IsChecked == true;
                commands.Add(new(monitoring ? "Stop monitoring" : "Start monitoring", "Audio", "\uE7F6", () =>
                {
                    MonitorButton.IsChecked = !monitoring;
                    OnMonitorClicked(this, new RoutedEventArgs());
                }, monitoring ? "Stop hearing yourself on headphones" : "Hear yourself on headphones", "headphones listen hear yourself"));
            }
        }

        // The slot distinguishes multiple instances of the same effect.
        var effects = editor.EffectList;
        for (var i = 0; i < effects.Count; i++)
        {
            var index = i;
            var (name, summary, glyph) = effects[i];
            commands.Add(new(name, $"In chain · {index + 1}", glyph, () => { ShowPage(chainPage); ShowMixerTab(EditorTab); editor.SelectEffect(index); },
                summary, "effect edit open jump"));
        }

        AddAppShareCommand(commands);

        if (ready)
        {
            if (_state?.Status != AudioStatus.Running && SoundCheckFlow.Supported(_engine?.Info.Capabilities))
            {
                commands.Add(new("Sound check", "Audio", "\uE720", () => _ = StartPreviewAsync(),
                    "Open mic setup to start a test", "test listen record playback hear myself"));
            }
            else if (SoundCheckFlow.Supported(_engine?.Info.Capabilities))
            {
                commands.Add(new("Sound check", "Audio", "\uE720", () =>
                {
                    ShowSettingsTab(AudioTab);
                    DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
                    {
                        SettingsSoundCheck.StartBringIntoView();
                        _ = SettingsSoundCheck.StartAsync();
                    });
                }, "Record 10 seconds of your mic with its effects, then hear it back", "test listen record playback hear myself"));
            }
        }

        // Keep recent plugins in usage order, ahead of the full library.
        var shelf = PluginShelf.State;
        var groups = chainReady && !headphones && !channel
            ? PluginLibrary.Group(EffectsEditor.AvailablePlugins).Where(g => !g.Surround && !shelf.IsHidden(g.Key)).ToList()
            : [];
        var recentKeys = shelf.Recent.ToList();
        var recentGroups = groups.Where(g => recentKeys.Contains(g.Key)).OrderBy(g => recentKeys.IndexOf(g.Key)).ToList();

        foreach (var group in recentGroups) { commands.Add(PluginCommand(group, "Add recent")); }
        AddSoundCommands(commands);
        if (!headphones && !channel) { AddPresetCommands(commands); }

        if (chainReady)
        {
            if (NoiseGuide.Offered(EffectKind.NoiseSuppression, excludeNoise, _engine?.Info.Capabilities))
            {
                commands.Add(NoiseToggleCommand(editor, chainPage));
            }
            foreach (var (kind, glyph, description) in EffectBrowser.BuiltInEffects)
            {
                if (!NoiseGuide.Offered(kind, excludeNoise, _engine?.Info.Capabilities)) { continue; }
                var effect = kind;
                commands.Add(new(EffectBrowser.Label(kind), "Add effect", glyph, () =>
                {
                    ShowPage(chainPage);
                    editor.Add(EffectBrowser.Default(effect));
                    ShowMixerTab(EditorTab);
                }, description, $"add new built-in {EffectBrowser.SearchTerms(EffectBrowser.Label(kind))}"));
            }
            foreach (var group in groups.Except(recentGroups)) { commands.Add(PluginCommand(group, "Add plugin")); }
        }

        AddSettingsCommands(commands, ready);
        return commands;
    }

    /// <summary>Ctrl+K's noise suppression switch for the mic chain.</summary>
    private Command NoiseToggleCommand(ChainEditor editor, MixerPage chainPage)
    {
        var action = NoiseGuide.Toggle(editor.Effects);
        var (title, detail) = NoiseGuide.ToggleText(action);
        var glyph = EffectBrowser.Glyph(new EffectConfig { Kind = EffectKind.NoiseSuppression });
        return new(title, "Audio", glyph, () =>
        {
            if (action == NoiseGuide.ToggleAction.Add)
            {
                ShowPage(chainPage);
                editor.Add(EffectBrowser.Default(EffectKind.NoiseSuppression));
                ShowMixerTab(EditorTab);
            }
            else
            {
                editor.SetEnabled(EffectKind.NoiseSuppression, action == NoiseGuide.ToggleAction.TurnOn);
            }
        }, detail, "noise reduction denoise suppression fan hum background room toggle");
    }

    private void AddPresetCommands(List<Command> commands)
    {
        foreach (var name in _presetNames)
        {
            var preset = name;
            commands.Add(new(preset, "Preset", "", () => _ = LoadPresetAsync(preset),
                _activePreset is { Starter: false } a && a.Name == preset ? "Loaded" : "Load this preset", "preset load"));
        }
        foreach (var starter in StarterPresets.All)
        {
            var choice = starter;
            commands.Add(new(choice.Name, "Built-in preset", "", () => _ = LoadStarterAsync(choice), choice.Description, "preset load starter"));
        }
        commands.Add(new("Save preset", "Preset", "", () => _ = SavePresetAsync(), "Ctrl+S", "preset store save"));
        commands.Add(new("Save as a new preset…", "Preset", "", () => OpenPresets(saveAs: true), "Ctrl+Shift+S", "preset store save as copy"));
        commands.Add(new("Presets…", "Preset", "", () => OpenPresets(saveAs: false), Keywords: "preset import export rename duplicate delete manage"));

    }

    private void AddSettingsCommands(List<Command> commands, bool ready)
    {
        if (ready && AudioControls.IsEnabled)
        {
            AddDevices(commands, CaptureDevice, "Input", "", "microphone mic record");
            AddDevices(commands, RenderDevice, "Output", "", "speaker headphones play");
        }

        if (ready && !CableCard.Busy && CableCard.Cables.Count > 0)
        {
            var inUse = CableSetup.InUse(CableCard.Cables, CurrentRenderId);
            if (inUse is not null)
            {
                commands.Add(new("Turn virtual mic off", "Virtual mic", "", () => _ = StopCableAsync(),
                    $"Play through {DeviceName(_cableRouting.OutputAfterCable)} instead", "cable stop off output"));
            }
            foreach (var cable in CableCard.Cables.Where(c => c != inUse))
            {
                var choice = cable;
                commands.Add(new(choice.Name, "Virtual mic", "", () => _ = SwitchCableAsync(choice),
                    "Send yap to other apps through this cable", "cable virtual mic route output discord obs"));
            }
        }
        if (ready && _state?.Settings.Headphones is { SourceDeviceId: { } source, OutputDeviceId: { } output } headphones)
        {
            commands.Add(new(headphones.Enabled ? "Turn headphone EQ off" : "Turn headphone EQ on", "Headphones", "",
                () => ConfigureHeadphones(new(!headphones.Enabled, source, output, headphones.GainDb)),
                FooterHeadphoneGuidance().Route ?? "Headphone EQ", "headphone eq listen music toggle"));
        }

        commands.Add(new("Check your mic level", "Input", "", () => DispatcherQueue.TryEnqueue(OpenGainCheck),
            $"Talk for {GainHint.CheckSeconds} seconds and get a gain suggestion", "gain level meter loud quiet input volume talk clip"));
        commands.Add(new("Virtual microphone", "Settings", "", () =>
        {
            ShowSettingsTab(AudioTab);
            DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () => VirtualMicCard.StartBringIntoView());
        }, "Send yap to Discord, OBS and other apps through a virtual cable", "cable vb voicemeeter route"));
        commands.Add(new("Scan for plugins", "Plugins", "", () => { ShowSettingsTab(PluginsTab); OnInspectPluginsClicked(this, new RoutedEventArgs()); },
            "Look for new VST3 and VST2 plugins", "vst vst2 vst3 find refresh"));
        commands.Add(new("Plugin library", "Settings", "", () => ShowSettingsTab(PluginsTab), "Favorites, hidden plugins and plugin folders", "vst folders"));
        commands.Add(new("Audio settings", "Settings", "", () => ShowSettingsTab(AudioTab), "Engine, buffer, sample rate and ASIO", "latency asio buffer"));
        commands.Add(new("Monitor mode", "Audio", "", () => FocusAudio(MonitorTapRow), "Choose which effects you hear", "listen lower delay"));
        commands.Add(new("ASIO buffer size", "Audio", "", () => FocusAudio(AsioBufferRow.Visibility == Visibility.Visible ? AsioBufferRow : EnginePresetRow), "Available in Custom with a compatible ASIO driver"));
        commands.Add(new("Safety margin", "Audio", "", () => FocusAudio(MarginMs.ActualHeight > 0 ? MarginMs : EnginePresetRow), "Choose Custom to adjust the extra audio buffer", "clicks gaps jitter"));
        commands.Add(new("Mic overview", "Mic", "\uE720", () =>
        {
            ShowPage(MixerPage.Effects);
            EffectsEditor.ShowOverview();
        }, "Check your mic, choose a starting sound or listen back"));
        commands.Add(new("Playback overview", "Headphones", "\uE7F6", () =>
        {
            ShowPage(MixerPage.Headphones);
            _headphoneView?.Editor.ShowOverview();
        }, "Check sound before and after headphone effects"));
        commands.Add(new("Headphone devices", "Headphones", "", ShowHeadphoneDevices, "Choose playback cable and headphones"));
        if (_state?.Status == AudioStatus.Running && SupportsDelay(_engine))
        {
            commands.Add(new("Delay breakdown", "Audio", "", ShowDelayDetails, "See which parts of the audio path add delay", "latency buffers"));
        }
        commands.Add(new("Hotkeys", "Settings", "", () => ShowSettingsTab(HotkeysTab),
            "Keys for mute, push-to-talk, the monitor and soundboard pads that work in any app", "global shortcut keyboard push to talk ptt mute bind key"));
        commands.Add(new("Appearance", "Settings", "", () => ShowSettingsTab(AppearanceTab), "Theme, background, tint and size", "theme color dark light mica acrylic"));
        foreach (var theme in new[] { "Dark", "Light", "System" })
        {
            var choice = theme;
            commands.Add(new($"{choice} theme", "Appearance", "", () => ThemeChoice.SelectedItem = choice, Keywords: "theme mode"));
        }
        commands.Add(new("Show setup guide", "Help", "\uE897", ShowSetupGuide,
            "Check your mic, try a sound and connect to other apps", "onboarding welcome start tour help first run wizard"));
        commands.Add(new("About yap", "Settings", "", () => ShowSettingsTab(AboutButton), Keywords: "version"));
        commands.Add(new("Customize footer…", "Appearance", "\uE70F", OpenFooterCustomizer, "Reorder, show or hide the meters, input, output, headphone EQ and buttons", "footer bar layout arrange hide show order"));
        if (ready) { commands.Add(new("Refresh devices", "Audio", "", () => OnRefreshClicked(this, new RoutedEventArgs()), Keywords: "reload rescan devices")); }
    }

    private void FocusAudio(FrameworkElement element)
    {
        ShowSettingsTab(AudioTab);
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () => element.StartBringIntoView());
    }

    private Command PluginCommand(PluginGroup group, string section)
    {
        var plugin = group.Preferred.Entry;
        return new(group.Name, section, EffectBrowser.PluginIcon, () =>
        {
            ShowPage(MixerPage.Effects);
            EffectsEditor.Add(new EffectConfig { Kind = EffectKind.Plugin, Plugin = plugin.ToPluginRef() });
            PluginShelf.Update(state => state.WithUsed(group.Key));
            ShowMixerTab(EditorTab);
        }, $"{group.Vendor} · {PluginLibrary.Category(group.SubCategories)} · {PluginLibrary.Format(plugin.ClassId)}",
            $"add plugin {string.Join(' ', group.Variants.Select(v => v.Label))}");
    }

    private static void AddDevices(List<Command> commands, ComboBox picker, string section, string glyph, string keywords)
    {
        if (picker.ItemsSource is not IEnumerable<DeviceChoice> choices) { return; }
        foreach (var choice in choices)
        {
            var device = choice;
            var current = ReferenceEquals(picker.SelectedItem, device) || (picker.SelectedItem is DeviceChoice selected && selected.Id == device.Id);
            commands.Add(new(device.Name, section, glyph, () => picker.SelectedItem = device,
                current ? $"Current {section.ToLowerInvariant()}" : $"Use as {section.ToLowerInvariant()}", keywords));
        }
    }
}
