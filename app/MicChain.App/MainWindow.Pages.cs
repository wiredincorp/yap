using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace MicChain.App;

/// <summary>
/// The mixer's pages: the effect chain, the soundboard and app audio. The
/// heading of each is a switcher between them; Ctrl+1, Ctrl+2 and Ctrl+3 go
/// straight to one.
/// </summary>
public sealed partial class MainWindow : IMixerHost
{
    private MixerPage _page = MixerPage.Effects;
    private SoundboardView? _soundboardView;
    private AppAudioView? _appAudioView;

    EngineConnection? IMixerHost.Engine => _engine;
    CancellationToken IMixerHost.Lifetime => _lifetime.Token;
    nint IMixerHost.WindowHandle => WinRT.Interop.WindowNative.GetWindowHandle(this);
    void IMixerHost.ShowMessage(string text) => ShowChainMessage(text);

    private void SetUpPages()
    {
        _soundboardView = new SoundboardView(this, SoundboardStore.Load(SoundboardStore.DefaultFolder), ShowPage);
        SoundboardHost.Content = _soundboardView;
        _appAudioView = new AppAudioView(this, ShowPage);
        AppAudioHost.Content = _appAudioView;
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
        // In the narrow layout the pages replace the Effects tab's view.
        if (MixerTabs.Visibility == Visibility.Visible && RoutingTab.IsChecked == true) { EffectsTab.IsChecked = true; }
        var previous = _page;
        _page = page;
        UpdateMixerView();
        if (previous != page) { Reveal(PageHost(page)); }
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
        {
            if (_page == MixerPage.Soundboard) { _soundboardView?.FocusFirst(); }
        });
    }

    private UIElement PageHost(MixerPage page) => page switch
    {
        MixerPage.Soundboard => SoundboardHost,
        MixerPage.AppAudio => AppAudioHost,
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
            : tab == PluginsTab ? PluginsScroll : tab == AboutButton ? AboutScroll : null;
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
                $"Ctrl+{(int)page + 1}", page == MixerPage.AppAudio ? "apps routing stream music game spotify browser" : "page sounds pads"));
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
