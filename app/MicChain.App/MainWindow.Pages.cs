using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace MicChain.App;

/// <summary>
/// Four sections share five direct shortcuts. Two jump to controls in Mixer.
/// </summary>
public sealed partial class MainWindow : IMixerHost
{
    private MixerPage _page = MixerPage.Effects;
    private SoundboardView? _soundboardView;
    private HeadphoneView? _headphoneView;
    private ChannelsView? _channelsView;
    private readonly ChainDraft _headphoneChain = new(state => state.Settings.Headphones?.Chain);
    private DeviceList _devices = new([]);
    private ChainEditor ActiveChainEditor => _page switch
    {
        MixerPage.Headphones when _headphoneView is { } view => view.Editor,
        MixerPage.Channels when _channelsView?.ShownEditor is { } channel => channel,
        _ => EffectsEditor,
    };

    EngineConnection? IMixerHost.Engine => _engine;
    CancellationToken IMixerHost.Lifetime => _lifetime.Token;
    nint IMixerHost.WindowHandle => WinRT.Interop.WindowNative.GetWindowHandle(this);
    void IMixerHost.ShowMessage(string text) => ShowChainMessage(text);

    private void SetUpPages()
    {
        SetUpNavigation();
        _soundboardView = new SoundboardView(this, SoundboardStore.Load(SoundboardStore.DefaultFolder), SoundboardViews.Parse(_preferences.SoundboardView))
        {
            HotkeyFor = id => _preferences.Hotkeys?.GetValueOrDefault(HotkeyAction.Pad(id)),
        };
        _soundboardView.ViewModeChanged += (_, mode) => { _preferences = _preferences with { SoundboardView = SoundboardViews.Saved(mode) }; SavePreferences(); };
        SoundboardHost.Content = _soundboardView;
        _channelsView = new ChannelsView(this, level => _soundboardView?.SetVolume(level))
        {
            EditorCreated = editor =>
            {
                editor.ListWidth = EffectsEditor.ListWidth;
                editor.LogicalWidth = EffectsEditor.LogicalWidth;
                editor.EditRequested += (_, _) => ShowMixerTab(EditorTab);
                editor.BrowserVisibilityChanged += OnBrowserVisibilityChanged;
                ApplyAppearance();
            },
            EditorChanged = () =>
            {
                if (_page == MixerPage.Channels) { EffectsTab.IsChecked = true; }
                UpdateMixerView();
            },
        };
        ChannelsHost.Content = _channelsView;
        foreach (var page in Enum.GetValues<MixerPage>())
        {
            var shortcut = new Microsoft.UI.Xaml.Input.KeyboardAccelerator
            {
                Key = Windows.System.VirtualKey.Number1 + (int)page,
                Modifiers = Windows.System.VirtualKeyModifiers.Control,
            };
            shortcut.Invoked += (_, e) => { NavigateTo(page); e.Handled = true; };
            Root.KeyboardAccelerators.Add(shortcut);
        }
        // The presets dialog grows from its middle as it opens, like the Ctrl+K card.
        PresetDialogCard.SizeChanged += (_, e) => PresetDialogCard.CenterPoint = new((float)(e.NewSize.Width / 2), (float)(e.NewSize.Height / 2), 0);
    }

    // Keep both keyboard destinations without treating app selection as another page.
    private void NavigateTo(MixerPage destination)
    {
        if (_closed || _guide.IsOpen) { return; }
        if (destination is not (MixerPage.AppAudio or MixerPage.Channels)) { ShowPage(destination); return; }
        _channelsView?.CloseEditor();
        ShowPage(MixerPage.Channels);
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
        {
            if (_page == MixerPage.Channels) { _channelsView?.JumpTo(apps: destination == MixerPage.AppAudio); }
        });
    }

    /// <summary>Shows a mixer page, leaving Settings or the preset dialog first.</summary>
    private void ShowPage(MixerPage page)
    {
        if (_closed || _guide.IsOpen) { return; }
        // Title bar tabs remain reachable above the search overlay.
        _palette.Close(restoreFocus: false);
        ShowMixer();
        if (page == MixerPage.Headphones && _headphoneView is null) { SetUpHeadphones(); }
        var previous = _page;
        if (previous != page) { RestoreSection(page); }
        UpdateMixerView();
        UpdateFooterHeadphones();
        if (previous != page && RoutingPage.Visibility != Visibility.Visible && !(page == MixerPage.Effects && EffectsEditor.HasEmbeddedEditor))
        {
            Motion.Enter(PageHost(page), dy: 5, duration: Motion.Fast);
        }
        if (page == MixerPage.Soundboard && SectionSoundboard.FocusState != FocusState.Keyboard)
        {
            DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
            {
                if (_page == MixerPage.Soundboard) { _soundboardView?.FocusFirst(); }
            });
        }
    }

    private void SetUpHeadphones()
    {
        var view = new HeadphoneView(ConfigureHeadphones, action => _ = RunHeadphoneActionAsync(action));
        _headphoneView = view;
        HeadphoneHost.Content = view;
        var editor = view.Editor;
        editor.BrowserVisibilityChanged += OnBrowserVisibilityChanged;
        editor.ListWidth = EffectsEditor.ListWidth;
        editor.LogicalWidth = EffectsEditor.LogicalWidth;
        editor.EditRequested += (_, _) => ShowMixerTab(EditorTab);
        editor.Message += (_, text) => ShowChainMessage(text);
        _headphoneChain.Replaced += editor.ShowDraft;
        editor.DraftEdited += (_, chain) => _headphoneChain.Edit(chain);
        editor.EditDebounced += (_, _) => { _headphoneChain.DebounceElapsed(); ApplyPendingChain(); };
        editor.ShowDraft(_headphoneChain.Draft);
        if (_engine is { } engine) { editor.ReadAnalysis = engine.TryReadHeadphoneAnalysis; }
        view.ShowDevices(_devices);
        view.ShowState(_state, _engine is not null);
        view.SetControlsEnabled(!_busy && _engine is not null);
        ApplyAppearance();
    }

    private void ConfigureHeadphones(HeadphoneConfiguration configuration) => _ = RunCommandAsync(async engine =>
    {
        ShowState(await engine.ConfigureHeadphonesAsync(configuration, _lifetime.Token), false);
    });

    /// <summary>The Headphones card's fix for what stands between the user and hearing the chain.</summary>
    private async Task RunHeadphoneActionAsync(HeadphoneAction action)
    {
        if (_state?.Settings.Headphones is not { SourceDeviceId: { } source, OutputDeviceId: { } output } settings) { return; }
        switch (action)
        {
            case HeadphoneAction.RouteWindows:
                await RunCommandAsync(async engine =>
                {
                    var current = new HeadphoneConfiguration(settings.Enabled, source, output, settings.GainDb);
                    // The engine moves Windows once per start; switching the option off and on moves it again.
                    if (settings.RouteWindowsOutput) { await engine.ConfigureHeadphonesAsync(current with { RouteWindowsOutput = false }, _lifetime.Token); }
                    ShowState(await engine.ConfigureHeadphonesAsync(current with { RouteWindowsOutput = true }, _lifetime.Token), false);
                });
                break;
            case HeadphoneAction.PlayOnHeadphones:
                var name = _devices.Devices.FirstOrDefault(d => d.Id == output)?.Name ?? settings.OutputDeviceName ?? "your headphones";
                var problem = UiTestSession.Active
                    ? "This test session does not change Windows sound settings."
                    : await Task.Run(() => WindowsAudioEndpoints.MovePlayback(source, output, name));
                ShowChainMessage(problem ?? $"Windows plays on {name} again.");
                break;
        }
    }

    private UIElement PageHost(MixerPage page) => page switch
    {
        MixerPage.Soundboard => SoundboardHost,
        MixerPage.Headphones => HeadphoneHost,
        MixerPage.Channels => ChannelsHost,
        _ => ChainControls,
    };

    /// <summary>
    /// A page, surface or section that just became visible settles into place:
    /// it fades up while rising a few pixels. The rise stays inside the window's
    /// gutter, so nothing is clipped on the way.
    /// </summary>
    private static void Reveal(UIElement page) => Motion.Enter(page, dy: Motion.Rise);

    /// <summary>The narrow layout's Routing tab, or back from it to the chain.</summary>
    private void RevealMixerTab(bool wasRouting)
    {
        var routing = RoutingPage.Visibility == Visibility.Visible;
        if (routing && !wasRouting) { Reveal(RoutingPage); }
        else if (!routing && wasRouting) { Reveal(ChainControls); }
    }

    /// <summary>A Settings section coming in; the plugin library's rows follow one after another.</summary>
    private void RevealSettingsSection(SelectorBarItem? tab)
    {
        if (SettingsSurface.Visibility != Visibility.Visible) { return; }
        UIElement? section = tab == AppearanceTab ? SettingsScroll : tab == AudioTab ? AudioScroll
            : tab == HotkeysTab ? HotkeysScroll : tab == PluginsTab ? PluginsScroll : tab == AboutButton ? AboutScroll : null;
        if (section is null) { return; }
        Reveal(section);
        if (tab == PluginsTab) { _library.PlayEntrance(); }
    }

    /// <summary>The presets dialog opening: the dimming fades in and the card drops into place.</summary>
    private void RevealPresets()
    {
        Motion.Enter(PresetScrim, dy: 0, duration: Motion.Fast);
        Motion.Enter(PresetDialogCard, dy: -Motion.Rise, fromScale: 0.98f);
    }

    /// <summary>Ctrl+K: the pages, the soundboard's sounds and stopping them.</summary>
    private void AddPageCommands(List<Command> commands)
    {
        foreach (var page in Enum.GetValues<MixerPage>())
        {
            var title = MixerPages.Title(page);
            commands.Add(new(title, "Go to", MixerPages.Glyph(page), () => NavigateTo(page),
                $"Ctrl+{(int)page + 1}", page switch
                {
                    MixerPage.AppAudio => "apps app audio mixer routing stream music game spotify browser",
                    MixerPage.Headphones => "headphone eq listen hear music output chain what you hear",
                    MixerPage.Channels => "channels mixer level mute meter groups second input microphone instrument",
                    MixerPage.Effects => "microphone voice effects chain",
                    _ => "page sounds pads",
                }));
        }
        if (_soundboardView is not { } soundboard) { return; }
        foreach (var clip in soundboard.Clips)
        {
            commands.Add(new(clip.Name, "Play sound", "", () => _ = soundboard.PlayFromPaletteAsync(clip),
                SoundboardView.Time(clip.LengthMs), "soundboard play sound clip"));
        }
        if (soundboard.Clips.Count > 0)
        {
            commands.Add(new("Stop all sounds", "Soundboard", "", () => _ = soundboard.StopAllAsync(), string.Empty, "soundboard silence"));
            commands.Add(new("Add sounds…", "Soundboard", "", () => { ShowPage(MixerPage.Soundboard); soundboard.PickFromPalette(); }, string.Empty, "soundboard import file mp3 wav"));
        }
    }
}
