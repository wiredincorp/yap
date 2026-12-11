using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace MicChain.App;

/// <summary>
/// The mixer pages share a heading switcher and Ctrl+1 through Ctrl+5 shortcuts.
/// </summary>
public sealed partial class MainWindow : IMixerHost
{
    private MixerPage _page = MixerPage.Effects;
    private SoundboardView? _soundboardView;
    private AppAudioView? _appAudioView;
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
        _soundboardView = new SoundboardView(this, SoundboardStore.Load(SoundboardStore.DefaultFolder), ShowPage);
        SoundboardHost.Content = _soundboardView;
        _appAudioView = new AppAudioView(this, ShowPage);
        _appAudioView.ShowDevices(_devices);
        _appAudioView.ShowState(_state);
        AppAudioHost.Content = _appAudioView;
        _channelsView = new ChannelsView(this, ShowPage, level => _soundboardView?.SetVolume(level))
        {
            EditorCreated = editor =>
            {
                editor.ListWidth = EffectsEditor.ListWidth;
                editor.LogicalWidth = EffectsEditor.LogicalWidth;
                editor.EditRequested += (_, _) => ShowMixerTab(EditorTab);
                ApplyAppearance();
            },
            EditorChanged = UpdateMixerView,
        };
        ChannelsHost.Content = _channelsView;
        EffectsEditor.TitleSlot.Content = MixerPages.Switcher(MixerPage.Effects, ShowPage);
        foreach (var page in Enum.GetValues<MixerPage>())
        {
            var shortcut = new Microsoft.UI.Xaml.Input.KeyboardAccelerator
            {
                Key = Windows.System.VirtualKey.Number1 + (int)page,
                Modifiers = Windows.System.VirtualKeyModifiers.Control,
            };
            shortcut.Invoked += (_, e) => { ShowPage(page); e.Handled = true; };
            Root.KeyboardAccelerators.Add(shortcut);
        }
        // The presets dialog grows from its middle as it opens, like the Ctrl+K card.
        PresetDialogCard.SizeChanged += (_, e) => PresetDialogCard.CenterPoint = new((float)(e.NewSize.Width / 2), (float)(e.NewSize.Height / 2), 0);
    }

    /// <summary>Shows a mixer page, leaving Settings or the preset dialog first.</summary>
    private void ShowPage(MixerPage page)
    {
        if (_closed) { return; }
        ShowMixer();
        if (page == MixerPage.Headphones && _headphoneView is null) { SetUpHeadphones(); }
        // In the narrow layout the pages replace the Effects tab's view.
        if (MixerTabs.Visibility == Visibility.Visible && (RoutingTab.IsChecked == true || page != _page)) { EffectsTab.IsChecked = true; }
        var previous = _page;
        _page = page;
        UpdateMixerView();
        UpdateFooterHeadphones();
        if (previous != page) { Reveal(PageHost(page)); }
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
        {
            if (_page == MixerPage.Soundboard) { _soundboardView?.FocusFirst(); }
        });
    }

    private void SetUpHeadphones()
    {
        var view = new HeadphoneView(ShowPage, ConfigureHeadphones, action => _ = RunHeadphoneActionAsync(action));
        _headphoneView = view;
        HeadphoneHost.Content = view;
        var editor = view.Editor;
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
        MixerPage.AppAudio => AppAudioHost,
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
            commands.Add(new(MixerPages.Title(page), "Go to", MixerPages.Glyph(page), () => ShowPage(page),
                $"Ctrl+{(int)page + 1}", page switch
                {
                    MixerPage.AppAudio => "apps routing stream music game spotify browser",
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
