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
    private readonly Motion.TabTransition _sectionMotion = new();
    private readonly Motion.TabTransition _mixerTabMotion = new();
    private readonly Motion.TabTransition _settingsMotion = new();
    private RadioButton? _settingsTab;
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
        _channelsView = new ChannelsView(this, new MixerActions(
            SetSoundboardVolume: level => _soundboardView?.SetVolume(level),
            SoundCount: () => _soundboardView?.Clips.Count ?? 0,
            OpenMicEffects: () => NavigateTo(MixerPage.Effects),
            OpenSoundboard: () => NavigateTo(MixerPage.Soundboard),
            ToggleMute: () => { MuteButton.IsChecked = MuteButton.IsChecked != true; OnMuteClicked(this, new RoutedEventArgs()); }))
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
        SetUpPresets();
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
        // Title bar tabs remain reachable via UI Automation while search is open.
        _palette.Close(restoreFocus: false);
        ShowMixer();
        if (page == MixerPage.Headphones && _headphoneView is null) { SetUpHeadphones(); }
        var previous = _page;
        var changed = previous != page;
        var previousHost = PageHost(previous);
        var canCrossFade = changed && RoutingPage.Visibility != Visibility.Visible && CanCrossFadeOut(previous);
        if (changed)
        {
            _mixerTabMotion.Finish();
            RestoreSection(page);
        }
        UpdateMixerView();
        UpdateFooterHeadphones();
        if (changed && RoutingPage.Visibility != Visibility.Visible)
        {
            var nextHost = PageHost(page);
            if (page == MixerPage.Effects && EffectsEditor.HasEmbeddedEditor)
            {
                _sectionMotion.Finish();
                Motion.Settle(nextHost);
            }
            else
            {
                var direction = SectionOrder(page) - SectionOrder(previous);
                Action? hideOutgoing = canCrossFade
                    ? () => { if (_page != previous) { previousHost.Visibility = Visibility.Collapsed; } }
                    : null;
                if (canCrossFade) { previousHost.Visibility = Visibility.Visible; }
                _sectionMotion.Switch(canCrossFade ? previousHost : null, nextHost, direction, hideOutgoing);
            }
        }
        if (page == MixerPage.Soundboard && SectionSoundboard.FocusState != FocusState.Keyboard)
        {
            DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
            {
                if (_page == MixerPage.Soundboard) { _soundboardView?.FocusFirst(); }
            });
        }
    }

    private bool CanCrossFadeOut(MixerPage page) => page switch
    {
        MixerPage.Soundboard => true,
        MixerPage.Channels => _channelsView?.ShownEditor is null,
        _ => false,
    };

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
        _headphoneChain.Replaced += chain => { editor.ShowDraft(chain); view.SyncChain(chain); };
        editor.DraftEdited += (_, chain) => _headphoneChain.Edit(chain);
        editor.EditDebounced += (_, _) => { _headphoneChain.DebounceElapsed(); ApplyPendingChain(); };
        editor.ShowDraft(_headphoneChain.Draft);
        editor.ShowOverview();
        view.SyncChain(_headphoneChain.Draft);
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
        var routing = _layoutMode?.Tabs == true && _page == MixerPage.Effects && RoutingTab.IsChecked == true;
        if (routing && !wasRouting)
        {
            _mixerTabMotion.Switch(null, RoutingPage, direction: 1);
        }
        else if (!routing && wasRouting)
        {
            RoutingPage.Visibility = Visibility.Visible;
            _mixerTabMotion.Switch(RoutingPage, ChainControls, direction: -1,
                hideOutgoing: () => { if (RoutingTab.IsChecked != true) { RoutingPage.Visibility = Visibility.Collapsed; } });
        }
    }

    /// <summary>A Settings section coming in, with directional cancellable transitions.</summary>
    private void ShowSettingsSection(RadioButton? selected)
    {
        var previous = _settingsTab;
        _settingsTab = selected;
        var nextScroll = SettingsSection(selected);
        var previousScroll = SettingsSection(previous);
        var animate = SettingsSurface.Visibility == Visibility.Visible && previous is not null && previous != selected && nextScroll is not null;

        if (!animate)
        {
            _settingsMotion.Finish();
            foreach (var scroll in new[] { SettingsScroll, AudioScroll, HotkeysScroll, PluginsScroll, AboutScroll })
            {
                scroll.Visibility = ReferenceEquals(scroll, nextScroll) ? Visibility.Visible : Visibility.Collapsed;
            }
            if (SettingsSurface.Visibility == Visibility.Visible && nextScroll is not null)
            {
                Motion.Settle(nextScroll);
                if (selected == PluginsTab && previous != selected) { _library.PlayEntrance(); }
            }
            return;
        }

        foreach (var scroll in new[] { SettingsScroll, AudioScroll, HotkeysScroll, PluginsScroll, AboutScroll })
        {
            if (!ReferenceEquals(scroll, nextScroll) && !ReferenceEquals(scroll, previousScroll) && !_settingsMotion.IsLeaving(scroll))
            {
                scroll.Visibility = Visibility.Collapsed;
            }
        }
        var direction = SettingsTabOrder(selected) - SettingsTabOrder(previous);
        Action? hidePrevious = previousScroll is not null
            ? () => { if (_settingsTab != previous) { previousScroll.Visibility = Visibility.Collapsed; } }
            : null;
        _settingsMotion.Switch(previousScroll, nextScroll!, direction, hidePrevious);
        if (selected == PluginsTab) { _library.PlayEntrance(); }
    }

    /// <summary>Show primary destinations in title bar order, keeping their original keyboard shortcuts.</summary>
    private void AddPageCommands(List<Command> commands)
    {
        foreach (var page in new[] { MixerPage.Effects, MixerPage.Headphones, MixerPage.Channels, MixerPage.Soundboard })
        {
            var title = MixerPages.Title(page);
            var description = page == MixerPage.Channels ? "Channel levels and shared apps" : MixerPages.Description(page);
            commands.Add(new(title, description, MixerPages.Glyph(page), () => NavigateTo(page),
                $"Ctrl+{(int)page + 1}", "go to " + (page switch
                {
                    MixerPage.Headphones => "headphone eq listen hear music output chain what you hear",
                    MixerPage.Channels => "channels mixer level mute meter groups second input microphone instrument apps share",
                    MixerPage.Effects => "microphone voice effects chain",
                    _ => "page sounds pads",
                })));
        }
    }

    private void AddAppShareCommand(List<Command> commands)
    {
        commands.Add(new(MixerPages.Title(MixerPage.AppAudio), MixerPages.Description(MixerPage.AppAudio),
            MixerPages.Glyph(MixerPage.AppAudio), () => NavigateTo(MixerPage.AppAudio),
            $"Ctrl+{(int)MixerPage.AppAudio + 1}", "go to apps app audio mixer routing stream music game spotify browser"));
    }

    private void AddSoundCommands(List<Command> commands)
    {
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
