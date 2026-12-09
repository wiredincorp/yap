using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace MicChain.App;

/// <summary>
/// The mixer pages share a heading switcher and Ctrl+1 through Ctrl+4 shortcuts.
/// </summary>
public sealed partial class MainWindow : IMixerHost
{
    private MixerPage _page = MixerPage.Effects;
    private SoundboardView? _soundboardView;
    private AppAudioView? _appAudioView;
    private HeadphoneView? _headphoneView;
    private readonly ChainDraft _headphoneChain = new(state => state.Settings.Headphones?.Chain);
    private DeviceList _devices = new([]);
    private ChainEditor ActiveChainEditor => _page == MixerPage.Headphones && _headphoneView is { } view ? view.Editor : EffectsEditor;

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
    }

    /// <summary>Shows a mixer page, leaving Settings or the preset dialog first.</summary>
    private void ShowPage(MixerPage page)
    {
        if (_closed) { return; }
        ShowMixer();
        if (page == MixerPage.Headphones && _headphoneView is null) { SetUpHeadphones(); }
        // In the narrow layout the pages replace the Effects tab's view.
        if (MixerTabs.Visibility == Visibility.Visible && (RoutingTab.IsChecked == true || page != _page)) { EffectsTab.IsChecked = true; }
        _page = page;
        UpdateMixerView();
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

    /// <summary>Ctrl+K: the pages, the soundboard's sounds and stopping them.</summary>
    private void AddPageCommands(List<Command> commands)
    {
        foreach (var page in Enum.GetValues<MixerPage>())
        {
            commands.Add(new(MixerPages.Title(page), "Go to", MixerPages.Glyph(page), () => ShowPage(page),
                $"Ctrl+{(int)page + 1}", page switch
                {
                    MixerPage.AppAudio => "apps routing stream music game spotify browser",
                    MixerPage.Headphones => "headphone eq listen hear music output chain",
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
