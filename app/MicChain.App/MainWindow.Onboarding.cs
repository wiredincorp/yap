using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;

namespace MicChain.App;

/// <summary>
/// The setup guide's steps (docs/ONBOARDING.md). Every control here acts through the
/// main window's own code: the footer menus' device choice, the Settings › Audio
/// cable card (moved in while its step shows), the preset menu's built-in presets,
/// and the footer's start, mute and monitor commands.
/// </summary>
public sealed partial class MainWindow
{
    private readonly OnboardingView _guide = new();
    private OnboardingView.Step[]? _guideSteps;
    private bool _refreshingGuide, _guideRefreshQueued;

    // What the guide's own mic test changed, so finishing can put it back.
    private bool _guideStartedAudio, _guideMuted, _guideMonitorOn;
    private bool _guideHeard, _recommendStarter;
    private readonly Button _guidePreview = new() { Content = "Start a muted mic test" };
    private readonly Button _guideFix = new();
    private readonly List<RadioButton> _guideChoices = [];
    private readonly StackPanel _otherPresets = new() { Spacing = 2 };
    private DateTime _guideLastVoice = DateTime.UtcNow;
    private readonly DispatcherTimer _guideQuietTimer = new() { Interval = TimeSpan.FromSeconds(1) };
    /// <summary>A voice (or any sound worth hearing) is louder than this, in dBFS.</summary>
    private const double GuideVoiceDb = -45;
    private static readonly TimeSpan GuideQuietAfter = TimeSpan.FromSeconds(6);

    // Shown on every step while the engine is away.
    private readonly InfoBar _guideEngine = new() { IsClosable = false, IsOpen = true };
    // Welcome
    private readonly TextBlock _guideEngineReady = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    // Your microphone
    private readonly ComboBox _guideInput = new() { Header = "Microphone", HorizontalAlignment = HorizontalAlignment.Stretch, DisplayMemberPath = "Name" };
    private readonly LevelMeter _guideMeter = new("Input", "SetupInputMeter");
    private readonly Button _guideTest = new() { Content = "Check my mic", Style = TextStyles.Get("AccentButtonStyle") };
    private readonly TextBlock _guideTestNote = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly TextBlock _guideQuiet = TextStyles.Text("Nothing yet? Check the mic's own mute switch, or try the other input below.", TextStyles.Caption, wrap: true);
    private readonly SoundCheckPanel _guideSoundCheck = new() { Visibility = Visibility.Collapsed };
    private readonly InfoBar _guideNoMic = new()
    {
        IsClosable = false, IsOpen = true, Severity = InfoBarSeverity.Warning, Title = "No microphone found",
        Message = "Plug one in, or turn it on in Windows sound settings. yap notices it automatically.",
    };
    private readonly InfoBar _guideMicProblem = new() { IsClosable = false, IsOpen = true, Severity = InfoBarSeverity.Warning, Title = "Audio" };
    private readonly StackPanel _guideChannelsPart = new() { Spacing = 4 };
    private readonly ComboBox _guideChannels = new() { Header = "Which input is your mic plugged into?", HorizontalAlignment = HorizontalAlignment.Stretch };
    // Other apps
    private readonly Border _guideCableHost = new();
    // Your sound
    private readonly StackPanel _guidePresets = new() { Spacing = 2 };
    private readonly TextBlock _guideReplaceNote = TextStyles.Text("Choosing one replaces the effects you have now. To keep them, save them as a preset first.", TextStyles.SecondaryCaption, wrap: true);
    private readonly ToggleSwitch _guideListen = new() { Header = "Hear yourself", OnContent = "On", OffContent = "Off" };
    private readonly ComboBox _guideMonitorDevice = new() { Header = "Through", HorizontalAlignment = HorizontalAlignment.Stretch, DisplayMemberPath = "Name" };
    // You're set
    private readonly TextBlock _guideMicSummary = TextStyles.Text("", TextStyles.SecondaryBody, wrap: true);
    private readonly TextBlock _guideCableSummary = TextStyles.Text("", TextStyles.SecondaryBody, wrap: true);
    private readonly TextBlock _guideSoundSummary = TextStyles.Text("", TextStyles.SecondaryBody, wrap: true);
    private readonly TextBlock _guideFinishNote = TextStyles.Text("", TextStyles.Caption, wrap: true);

    private void SetUpSetupGuide()
    {
        // The whole window, title bar and footer too, above the palette. The
        // caption buttons stay on top of it, and the title bar still drags
        // the window (UpdateTitleBarRegions lets no control through meanwhile).
        Grid.SetRow(_guide, 0);
        Grid.SetRowSpan(_guide, 4);
        Root.Children.Add(_guide);
        _guide.StepChanging += OnGuideStepChanging;
        _guide.Closed += (_, _) => _guideCleanup = OnGuideClosedAsync();
        _guideQuietTimer.Tick += (_, _) => ShowGuideQuietHint();
        CableCard.StatusChanged += (_, _) => QueueSetupGuideRefresh();
        Root.Loaded += (_, _) =>
        {
            if (!OnboardingFlow.OpensAtStart(_preferences)) { return; }
            // After the first layout, so the card opens at the window's final size.
            DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, ShowSetupGuide);
        };
    }

    /// <summary>Opens the guide at the saved step or the welcome page: on a fresh install, from the yap menu and from Ctrl+K.</summary>
    private void ShowSetupGuide()
    {
        if (_guide.IsOpen || _closed || !_guideCleanup.IsCompleted) { return; }
        if (_palette.IsOpen) { _palette.Close(restoreFocus: false); }
        ShowMixer();
        ShowPage(MixerPage.Effects);
        ShowMixerTab(EffectsTab);
        _guideHeard = false;
        _recommendStarter = _preferences.SetupGuideSeen == false;
        _guideSteps ??= BuildGuideSteps();
        // Seen as soon as it opens: a crash or a closed window mid-guide does not bring it back unasked.
        if (_preferences.SetupGuideSeen != true) { _preferences = _preferences with { SetupGuideSeen = true }; SavePreferences(); }
        _guideStartedAudio = _guideMuted = _guideMonitorOn = false;
        // Modal, like yap's other dialogs: the mixer and the yap menu wait.
        MainSurface.IsEnabled = false;
        foreach (Control tab in SectionTabs.Children) { tab.IsEnabled = false; }
        SearchCommands.IsEnabled = false;
        LogoMenuButton.IsEnabled = false;
        EffectsEditor.SetOverlayOpen(true);
        RefreshSetupGuide();
        _guide.Open(_guideSteps, _preferences.SetupStep ?? 0);
        QueueTitleBarRegions();
    }

    private OnboardingView.Step[] BuildGuideSteps() =>
    [
        new("Welcome to yap",
            "We'll check your mic, improve your sound and help you connect to Discord or other apps.",
            WelcomeContent(), "Get started"),
        new("Your microphone",
            "Choose your mic. Start the check and speak normally for five seconds.",
            MicrophoneContent(), "Next"),
        new("Pick a starting sound",
            "Choose a preset to apply it now. Listen back and try another if you like.",
            SoundContent(), "Next"),
        new("Connect to other apps",
            "A virtual cable carries your processed voice to Discord, OBS and games. Keep your real mic selected in yap.",
            OtherAppsContent(), "Next"),
        new("Setup summary", string.Empty, DoneContent(), "Open mixer"),
    ];

    // ---- Step content -------------------------------------------------------

    private StackPanel WelcomeContent()
    {
        var panel = new StackPanel { Spacing = 12 };
        foreach (var (glyph, text) in new[]
        {
            ("", "Choose your microphone and check that yap hears it"),
            ("", "Pick a sound and listen back"),
            ("", "Connect to Discord, OBS and games"),
        })
        {
            panel.Children.Add(GuideLine(glyph, text, null));
        }
        AutomationProperties.SetAutomationId(_guideEngineReady, "SetupEngineStatus");
        _guideEngineReady.Margin = new(0, 4, 0, 0);
        panel.Children.Add(_guideEngineReady);
        return panel;
    }

    private StackPanel MicrophoneContent()
    {
        AutomationProperties.SetAutomationId(_guideInput, "SetupInput");
        AutomationProperties.SetName(_guideInput, "Microphone");
        _guideInput.SelectionChanged += async (_, _) =>
        {
            if (_refreshingGuide || _guideInput.SelectedItem is not DeviceChoice choice) { return; }
            _guideHeard = false;
            await SelectComboChoiceAsync(CaptureDevice, choice.Id);
        };
        AutomationProperties.SetAutomationId(_guideTest, "SetupMicTest");
        _guideTest.Click += async (_, _) =>
        {
            await StartMicTestAsync();
            if (_guide.IsOpen && _guide.Index == OnboardingFlow.Microphone
                && _state?.Status == AudioStatus.Running && GainCheckAvailability().Available)
            {
                await _guideGainCheck.RunAsync();
            }
        };
        AutomationProperties.SetAutomationId(_guideTestNote, "SetupMicTestNote");
        AutomationProperties.SetLiveSetting(_guideTestNote, Microsoft.UI.Xaml.Automation.Peers.AutomationLiveSetting.Polite);
        _guideQuiet.Visibility = Visibility.Collapsed;
        AutomationProperties.SetLiveSetting(_guideQuiet, Microsoft.UI.Xaml.Automation.Peers.AutomationLiveSetting.Polite);
        var soundSettings = new HyperlinkButton { Content = "Open Windows sound settings", Padding = new(0) };
        soundSettings.Click += (_, _) => OpenGuideLink("ms-settings:sound");
        _guideNoMic.Content = soundSettings;
        AutomationProperties.SetAutomationId(_guideChannels, "SetupInputChannels");
        AutomationProperties.SetName(_guideChannels, "Which input is your mic plugged into?");
        _guideChannels.SelectionChanged += async (_, _) =>
        {
            if (_refreshingGuide || _guideChannels.SelectedItem is not InputChannelChoice choice) { return; }
            _guideHeard = false;
            await ApplyInputChannelsAsync(choice);
        };
        _guideChannelsPart.Children.Add(_guideChannels);
        _guideChannelsPart.Children.Add(TextStyles.Text("Most mics use Input 1. A mono choice puts your voice in both ears.", TextStyles.SecondaryCaption, wrap: true));

        var test = new StackPanel { Spacing = 12 };
        test.Children.Add(_guideMeter);
        test.Children.Add(TextStyles.Text("Aim for the shaded band when speaking normally. This is your level before effects.", TextStyles.SecondaryCaption, wrap: true));
        var row = new Grid { ColumnSpacing = 12 };
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        _guideTest.VerticalAlignment = VerticalAlignment.Center;
        _guideTestNote.VerticalAlignment = VerticalAlignment.Center;
        row.Children.Add(_guideTest);
        row.Children.Add(_guideTestNote); Grid.SetColumn(_guideTestNote, 1);
        test.Children.Add(row);
        test.Children.Add(_guideQuiet);
        // Once the mic is heard: talk for 5 seconds for a gain suggestion (GainHint).
        test.Children.Add(_guideGainCheck);
        // Once yap hears the mic: hear yourself as others will.
        AutomationProperties.SetAutomationId(_guideSoundCheck, "SetupSoundCheck");

        var panel = new StackPanel { Spacing = 16 };
        panel.Children.Add(_guideNoMic);
        panel.Children.Add(_guideInput);
        panel.Children.Add(TextStyles.Card(test));
        panel.Children.Add(_guideMicProblem);
        panel.Children.Add(_guideChannelsPart);
        return panel;
    }

    private StackPanel OtherAppsContent()
    {
        var card = TextStyles.Card(_guideCableHost);
        var panel = new StackPanel { Spacing = 12 };
        panel.Children.Add(card);
        panel.Children.Add(TextStyles.Text("You can do this later in Settings › Audio › Virtual microphone.", TextStyles.SecondaryCaption, wrap: true));
        return panel;
    }

    private StackPanel SoundContent()
    {
        foreach (var starter in StarterPresets.All.OrderBy(s => s.Name switch { "Clean voice" => 0, "Noisy room" => 1, "Game chat" => 2, _ => 3 }))
        {
            var choice = starter;
            var text = new StackPanel { Spacing = 0 };
            text.Children.Add(TextStyles.Text(choice.Name == "Clean voice" ? "Clean voice  ·  Recommended" : choice.Name, TextStyles.Body, wrap: true));
            text.Children.Add(TextStyles.Text(choice.Description, TextStyles.SecondaryCaption, wrap: true));
            var radio = new RadioButton { Content = text, GroupName = "SetupGuidePreset", Tag = choice.Name, HorizontalAlignment = HorizontalAlignment.Stretch, Padding = new(8, 6, 0, 6) };
            AutomationProperties.SetName(radio, $"{choice.Name}: {choice.Description}");
            AutomationProperties.SetAutomationId(radio, $"SetupPreset{StarterPresets.All.ToList().IndexOf(choice)}");
            radio.Checked += async (_, _) =>
            {
                if (_refreshingGuide) { return; }
                await LoadStarterAsync(choice);
            };
            _guideChoices.Add(radio);
            (_guideChoices.Count <= 3 ? _guidePresets : _otherPresets).Children.Add(radio);
        }
        AutomationProperties.SetName(_guidePresets, "Built-in presets");
        AutomationProperties.SetAutomationId(_guideReplaceNote, "SetupReplaceNote");

        AutomationProperties.SetAutomationId(_guideListen, "SetupListen");
        AutomationProperties.SetName(_guideListen, "Hear yourself");
        _guideListen.Toggled += async (_, _) =>
        {
            if (_refreshingGuide) { return; }
            await SetGuideMonitorAsync(_guideListen.IsOn);
        };
        AutomationProperties.SetAutomationId(_guideMonitorDevice, "SetupMonitorDevice");
        AutomationProperties.SetName(_guideMonitorDevice, "Hear yourself through");
        _guideMonitorDevice.SelectionChanged += async (_, _) =>
        {
            if (_refreshingGuide || _guideMonitorDevice.SelectedItem is not DeviceChoice choice) { return; }
            await SelectComboChoiceAsync(MonitorDevice, choice.Id);
        };
        var feedback = new InfoBar
        {
            IsClosable = false, IsOpen = true, Severity = InfoBarSeverity.Warning, Title = "Use headphones",
            Message = "Listening through speakers can cause loud feedback.",
        };
        AutomationProperties.SetAutomationId(feedback, "SetupFeedbackWarning");
        var listen = new StackPanel { Spacing = 12 };
        listen.Children.Add(feedback);
        listen.Children.Add(_guideListen);
        listen.Children.Add(_guideMonitorDevice);
        listen.Children.Add(TextStyles.Text("Turns off when you leave this step. The monitor button in the footer does the same any time.", TextStyles.SecondaryCaption, wrap: true));

        var panel = new StackPanel { Spacing = 12 };
        panel.Children.Add(_guidePresets);
        panel.Children.Add(new Expander { Header = "More sounds", Content = _otherPresets, HorizontalAlignment = HorizontalAlignment.Stretch });
        panel.Children.Add(_guideReplaceNote);
        _guidePreview.Click += async (_, _) => await StartMicTestAsync();
        panel.Children.Add(_guidePreview);
        panel.Children.Add(_guideSoundCheck);
        panel.Children.Add(new Expander { Header = "Listen live on headphones", Content = listen, HorizontalAlignment = HorizontalAlignment.Stretch });
        return panel;
    }

    private StackPanel DoneContent()
    {
        var summary = new StackPanel { Spacing = 12 };
        summary.Children.Add(SummaryLine("Microphone", _guideMicSummary));
        summary.Children.Add(SummaryLine("Other apps", _guideCableSummary));
        summary.Children.Add(SummaryLine("Sound", _guideSoundSummary));
        AutomationProperties.SetAutomationId(_guideMicSummary, "SetupSummaryMic");
        AutomationProperties.SetAutomationId(_guideCableSummary, "SetupSummaryCable");
        AutomationProperties.SetAutomationId(_guideSoundSummary, "SetupSummarySound");

        _guideCableSummary.IsTextSelectionEnabled = true;
        _guideFix.Click += (_, _) => _guide.Go(_guideFix.Tag is int step ? step : OnboardingFlow.Microphone);
        AutomationProperties.SetAutomationId(_guideFinishNote, "SetupFinishNote");
        var panel = new StackPanel { Spacing = 16 };
        panel.Children.Add(TextStyles.Card(summary));
        panel.Children.Add(_guideFix);
        panel.Children.Add(_guideFinishNote);
        panel.Children.Add(TextStyles.Text("Use Ctrl+K to find a device, preset or setting. Reopen setup from the yap menu.", TextStyles.SecondaryCaption, wrap: true));
        return panel;
    }

    private static StackPanel SummaryLine(string title, TextBlock value)
    {
        var line = new StackPanel { Spacing = 2 };
        line.Children.Add(TextStyles.Text(title, TextStyles.TertiaryCaption));
        line.Children.Add(value);
        return line;
    }

    /// <summary>An icon, a short title and an optional line under it (and a link), as in the palette's rows.</summary>
    private static Grid GuideLine(string glyph, string title, string? detail, FrameworkElement? link = null)
    {
        var row = new Grid { ColumnSpacing = 12 };
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        var icon = new FontIcon { Glyph = glyph, FontSize = 16, Width = 20, VerticalAlignment = VerticalAlignment.Top, Margin = new(0, 2, 0, 0) };
        AutomationProperties.SetAccessibilityView(icon, Microsoft.UI.Xaml.Automation.Peers.AccessibilityView.Raw);
        row.Children.Add(icon);
        var text = new StackPanel { Spacing = 0 };
        text.Children.Add(TextStyles.Text(title, TextStyles.Body, wrap: true));
        if (detail is not null) { text.Children.Add(TextStyles.Text(detail, TextStyles.SecondaryCaption, wrap: true)); }
        if (link is not null) { text.Children.Add(link); }
        row.Children.Add(text); Grid.SetColumn(text, 1);
        return row;
    }

    private void OpenGuideLink(string target)
    {
        try { System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(target) { UseShellExecute = true })?.Dispose(); }
        catch (Exception error) when (error is System.ComponentModel.Win32Exception or InvalidOperationException)
        { ShowChainMessage($"Could not open Windows sound settings. {error.Message}"); }
    }

    // ---- Steps coming and going ---------------------------------------------

    private void OnGuideStepChanging(object? sender, (int From, int To) change)
    {
        if (change.From == OnboardingFlow.Sound && change.To >= 0) { _ = _guideSoundCheck.CancelAsync(); }
        if (change.From == OnboardingFlow.OtherApps) { ReturnCableCard(); }
        // Closing undoes the preview in OnGuideClosedAsync, in order with the rest.
        if (change.From == OnboardingFlow.Sound && change.To >= 0 && _guideMonitorOn) { _ = SetGuideMonitorAsync(false); }
        if (change.To == OnboardingFlow.OtherApps) { BorrowCableCard(); }
        if (change.To == OnboardingFlow.Microphone) { _guideLastVoice = DateTime.UtcNow; _guideQuietTimer.Start(); }
        else { _guideQuietTimer.Stop(); _guideQuiet.Visibility = Visibility.Collapsed; }
        if (change.To >= 0)
        {
            int? resume = change.To == OnboardingFlow.Done ? null : Math.Max(1, change.To);
            _preferences = _preferences with { SetupStep = resume };
            SavePreferences();
            if (change.To == OnboardingFlow.Sound && _recommendStarter)
            {
                _recommendStarter = false;
                DispatcherQueue.TryEnqueue(async () =>
                {
                    if (await WaitIdleAsync() && _guide.IsOpen && _guide.Index == OnboardingFlow.Sound
                        && _activePreset is null && !_chain.IsDirty && _state is { Settings.Chain.Effects.Count: 0 })
                    {
                        await LoadStarterAsync(StarterPresets.All.First(s => s.Name == "Clean voice"));
                    }
                });
            }
        }
        QueueSetupGuideRefresh();
    }

    private Task _guideCleanup = Task.CompletedTask;

    private async Task OnGuideClosedAsync()
    {
        _guideQuietTimer.Stop();
        MainSurface.IsEnabled = PresetOverlay.Visibility != Visibility.Visible;
        foreach (Control tab in SectionTabs.Children) { tab.IsEnabled = true; }
        LogoMenuButton.IsEnabled = SearchCommands.IsEnabled = true;
        UpdateOverview();
        EffectsEditor.SetOverlayOpen(false);
        QueueTitleBarRegions();
        if (FocusManager.GetFocusedElement(Root.XamlRoot) is null) { LogoMenuButton.Focus(FocusState.Programmatic); }
        if (!_closed && _page == MixerPage.Effects && EffectsEditor.View == ChainView.Split) { EffectsEditor.ShowOverview(); }
        await _guideSoundCheck.CancelAsync();
        if (_guideMonitorOn) { await SetGuideMonitorAsync(false); }
        if (_guideStartedAudio) { await WaitIdleAsync(); }
        var cleanup = OnboardingFlow.Cleanup(_guideStartedAudio, _guideMuted, OutputIsCable,
            _state?.Settings.Enabled == true, _state?.Settings.Muted == true);
        _guideStartedAudio = _guideMuted = false;
        if (cleanup.StopAudio && await WaitIdleAsync()) { await StopAudioAsync(); }
        if (cleanup.Unmute && await WaitIdleAsync() && _state is { Settings.Enabled: false })
        {
            MuteButton.IsChecked = false;
            await ApplyMuteAsync();
        }
    }

    /// <summary>The Settings › Audio cable card, in the guide while its step shows. One card, one set of checks.</summary>
    private void BorrowCableCard()
    {
        if (_guideCableHost.Child == CableCard) { return; }
        VirtualMicCard.Child = null;
        _guideCableHost.Child = CableCard;
        // Its "Choose input" fix goes to the guide's microphone step, not the mixer behind the guide.
        CableCard.ChooseInput = () => _guide.Go(OnboardingFlow.Microphone);
        _ = CableCard.RefreshAsync();
    }

    private void ReturnCableCard()
    {
        if (_guideCableHost.Child != CableCard) { return; }
        _guideCableHost.Child = null;
        VirtualMicCard.Child = CableCard;
        CableCard.ChooseInput = OpenInputPicker;
    }

    // ---- The mic test ---------------------------------------------------------

    /// <summary>yap sends to a virtual cable now, so other apps hear it rather than the speakers.</summary>
    private bool OutputIsCable => CableSetup.InUse(CableCard.Cables, CurrentRenderId) is not null;

    /// <summary>Waits for the engine command in flight; false when the engine is gone or it takes too long.</summary>
    private async Task<bool> WaitIdleAsync()
    {
        for (var waited = 0; _busy && !_closed && waited < 10_000; waited += 50) { await Task.Delay(50); }
        return !_busy && !_closed && _engine is not null;
    }

    /// <summary>
    /// Starts audio as the play button does; first mutes the output unless it goes to a
    /// virtual cable, so a new install's speakers do not play your voice.
    /// </summary>
    private async Task StartMicTestAsync()
    {
        if (!await WaitIdleAsync() || !_guide.IsOpen || _state is not { } state || state.Settings.Enabled) { return; }
        if (OnboardingFlow.MuteForTest(OutputIsCable, MuteButton.IsChecked == true))
        {
            // The start below sends the footer's mute state with the rest of the configuration.
            MuteButton.IsChecked = true;
            _guideMuted = true;
        }
        _guideStartedAudio = true;
        _guideLastVoice = DateTime.UtcNow;
        // The button hides once audio runs; focus must not fall to Skip, where Enter would end the guide.
        var focus = _guideTest.FocusState;
        await StartAudioAsync();
        RefreshSetupGuide();
        if (focus != FocusState.Unfocused) { _guide.FocusNext(focus); }
    }

    /// <summary>The footer's monitor toggle; turning it on starts the mic test if audio is stopped.</summary>
    private async Task SetGuideMonitorAsync(bool on)
    {
        if (on && _state?.Settings.Enabled != true) { await StartMicTestAsync(); }
        if (!await WaitIdleAsync()) { RefreshSetupGuide(); return; }
        if (on && (!_guide.IsOpen || _guide.Index != OnboardingFlow.Sound)) { return; }
        if ((MonitorButton.IsChecked == true) != on)
        {
            MonitorButton.IsChecked = on;
            await ApplyMonitorAsync();
        }
        // Only a monitor the guide turned on is turned off when its step ends.
        _guideMonitorOn = on && MonitorButton.IsChecked == true;
        if (_guideMonitorOn && (!_guide.IsOpen || _guide.Index != OnboardingFlow.Sound))
        {
            await SetGuideMonitorAsync(false);
            return;
        }
        RefreshSetupGuide();
    }

    /// <summary>The guide's meter shows the same input peaks as the footer's.</summary>
    private void PushSetupGuideMeter(double inputPeak)
    {
        if (!_guide.IsOpen) { return; }
        var db = 20 * Math.Log10(Math.Max(inputPeak, 1e-7));
        if (_guide.Index == OnboardingFlow.Microphone) { _guideMeter.Push(db); }
        if (db > GuideVoiceDb)
        {
            _guideLastVoice = DateTime.UtcNow;
            if (!_guideHeard) { _guideHeard = true; QueueSetupGuideRefresh(); }
        }
    }

    private void ShowGuideQuietHint()
    {
        var quiet = _guide.IsOpen && _guide.Index == OnboardingFlow.Microphone && _state?.Status == AudioStatus.Running
            && DateTime.UtcNow - _guideLastVoice > GuideQuietAfter;
        var visibility = quiet ? Visibility.Visible : Visibility.Collapsed;
        if (_guideQuiet.Visibility != visibility) { _guideQuiet.Visibility = visibility; }
    }

    // ---- Showing what the window knows -----------------------------------------

    /// <summary>Called wherever the engine, devices, presets or cable change; coalesced to once per frame.</summary>
    private void QueueSetupGuideRefresh()
    {
        if (!_guide.IsOpen || _guideRefreshQueued) { return; }
        _guideRefreshQueued = true;
        DispatcherQueue.TryEnqueue(() => { _guideRefreshQueued = false; RefreshSetupGuide(); });
    }

    private void RefreshSetupGuide()
    {
        if (_guideSteps is null || _closed) { return; }
        _refreshingGuide = true;
        try
        {
            var connected = _engine is not null;
            var ready = connected && !_busy;
            ShowGuideEngine(connected);

            // Microphone
            var inputs = CaptureDevice.ItemsSource;
            if (!ReferenceEquals(_guideInput.ItemsSource, inputs)) { _guideInput.ItemsSource = inputs; }
            if (_guideInput.SelectedIndex != CaptureDevice.SelectedIndex) { _guideInput.SelectedIndex = CaptureDevice.SelectedIndex; }
            _guideInput.IsEnabled = ready;
            var noMic = connected && !_devices.Devices.Any(d => d.Flow == DataFlow.Capture);
            _guideNoMic.Visibility = noMic ? Visibility.Visible : Visibility.Collapsed;
            var running = _state?.Settings.Enabled == true;
            _guideTest.Visibility = running ? Visibility.Collapsed : Visibility.Visible;
            _guidePreview.Content = OutputIsCable ? "Start audio on the virtual cable" : "Start a muted mic test";
            _guidePreview.Visibility = running ? Visibility.Collapsed : Visibility.Visible;
            _guidePreview.IsEnabled = ready && !noMic;
            _guideSoundCheck.Visibility = running && SoundCheckFlow.Supported(_engine?.Info.Capabilities) ? Visibility.Visible : Visibility.Collapsed;
            // Without the button the note starts at the left edge.
            Grid.SetColumn(_guideTestNote, running ? 0 : 1);
            Grid.SetColumnSpan(_guideTestNote, running ? 2 : 1);
            _guideTest.IsEnabled = ready && !noMic;
            _guideTestNote.Text = !connected ? "The mic test needs the audio engine."
                : !running ? (OutputIsCable ? "Starts yap. Your voice goes to the virtual cable." : "yap starts with its output muted, so your voice won't play from your speakers.")
                : _state?.Status == AudioStatus.Running ? (MuteButton.IsChecked == true ? "Listening. The output is muted for the test." : "Listening.")
                : "Starting…";
            var problem = _state is { } state ? AudioNotices.Problem(state) : null;
            _guideMicProblem.Message = problem?.Message ?? string.Empty;
            _guideMicProblem.Severity = problem?.IsError == true ? InfoBarSeverity.Error : InfoBarSeverity.Warning;
            _guideMicProblem.Visibility = problem is null ? Visibility.Collapsed : Visibility.Visible;
            ShowGuideChannels(ready);
            if (_state?.Status != AudioStatus.Running) { _guideMeter.Reset(); }
            var heard = _state?.Status == AudioStatus.Running ? Visibility.Visible : Visibility.Collapsed;
            if (_guideGainCheck.Visibility != heard) { _guideGainCheck.Visibility = heard; }
            UpdateGainCheck();

            // Your sound
            foreach (var radio in _guideChoices)
            {
                var chosen = _activePreset is { Starter: true } active && active.Name == (string)radio.Tag;
                if (radio.IsChecked != chosen) { radio.IsChecked = chosen; }
                radio.IsEnabled = ready;
            }
            var effects = _state?.Settings.Chain?.Effects.Count ?? 0;
            _guideReplaceNote.Visibility = effects > 0 && _activePreset is not { Starter: true } ? Visibility.Visible : Visibility.Collapsed;
            if (_guideListen.IsOn != (MonitorButton.IsChecked == true)) { _guideListen.IsOn = MonitorButton.IsChecked == true; }
            _guideListen.IsEnabled = ready;
            var monitors = MonitorDevice.ItemsSource;
            if (!ReferenceEquals(_guideMonitorDevice.ItemsSource, monitors)) { _guideMonitorDevice.ItemsSource = monitors; }
            if (_guideMonitorDevice.SelectedIndex != MonitorDevice.SelectedIndex) { _guideMonitorDevice.SelectedIndex = MonitorDevice.SelectedIndex; }
            _guideMonitorDevice.IsEnabled = ready;

            var routed = CableCard.Status?.Working == true && _state?.Status == AudioStatus.Running && !noMic;
            var verified = routed && CableCard.SignalVerified;
            var heardInput = connected && !noMic && _guideHeard;
            _guideMicSummary.Text = $"{GuideMicName()} · {(heardInput ? "Signal detected" : "Signal not checked")}";
            _guideCableSummary.Text = CableCard.Status switch
            {
                { Working: true, Cable: { } cable } => (verified ? "Signal verified. " : "Signal not verified. ")
                    + $"In Discord, choose “{cable.Recording.Name}” as your input device. Use the same microphone in OBS or games.",
                { Stage: CableStage.Routed } => "Check your virtual microphone before opening Discord.",
                _ => "Other apps are not connected yet.",
            };
            _guideSoundSummary.Text = _activePreset?.Name ?? (effects > 0 ? "Your own effects" : "No effects");
            _guideFix.Tag = heardInput ? OnboardingFlow.OtherApps : OnboardingFlow.Microphone;
            _guideFix.Content = !heardInput ? "Check my microphone" : routed ? "Check virtual microphone" : "Connect to other apps";
            _guideFix.Visibility = verified && heardInput ? Visibility.Collapsed : Visibility.Visible;
            _guideFinishNote.Text = OnboardingFlow.FinishNote(_guideStartedAudio && running, OutputIsCable && running);
            _guideFinishNote.Visibility = _guideFinishNote.Text.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
            if (_guide.IsOpen && _guide.Index >= 0)
            {
                var step = _guideSteps[_guide.Index];
                var title = _guide.Index == OnboardingFlow.Done
                    ? OnboardingFlow.SummaryTitle(connected && !noMic, heardInput, routed, verified) : step.Title;
                var skip = _guide.Index == OnboardingFlow.OtherApps && !routed;
                _guide.UpdateStep(title, skip ? "Set up later" : step.NextLabel,
                    !skip && (_guide.Index != OnboardingFlow.Microphone || heardInput));
            }
        }
        finally { _refreshingGuide = false; }
    }

    /// <summary>The engine notice on every step, and the Welcome step's status line.</summary>
    private void ShowGuideEngine(bool connected)
    {
        if (connected)
        {
            _guide.Notice = null;
            _guideEngineReady.Text = "Ready to check your microphone.";
            return;
        }
        _guideEngineReady.Text = string.Empty;
        var failed = EngineError.IsOpen;
        _guideEngine.Severity = failed ? InfoBarSeverity.Error : InfoBarSeverity.Informational;
        _guideEngine.Title = failed ? "yap's audio engine isn't running" : "Starting the audio engine…";
        _guideEngine.Message = failed ? EngineError.Message ?? string.Empty : string.Empty;
        if (failed && _guideEngine.ActionButton is null)
        {
            var reconnect = new Button { Content = "Reconnect" };
            AutomationProperties.SetAutomationId(reconnect, "SetupReconnect");
            reconnect.Click += async (_, _) => await ConnectAsync();
            _guideEngine.ActionButton = reconnect;
        }
        else if (!failed) { _guideEngine.ActionButton = null; }
        AutomationProperties.SetAutomationId(_guideEngine, "SetupEngineNotice");
        _guide.Notice = _guideEngine;
    }

    /// <summary>The input channel choice, for devices with two or more inputs and engines that take a mode.</summary>
    private void ShowGuideChannels(bool ready)
    {
        var show = SupportsInputChannels(_engine) && _state is not null && InputChannelCount() >= 2;
        _guideChannelsPart.Visibility = show ? Visibility.Visible : Visibility.Collapsed;
        if (!show || _state is not { } state) { return; }
        var choices = InputChannelChoices.For(InputChannelCount(), state.Settings);
        if (_guideChannels.ItemsSource is not IReadOnlyList<InputChannelChoice> shown || !shown.Select(c => c.Label).SequenceEqual(choices.Select(c => c.Label)))
        {
            _guideChannels.ItemsSource = choices;
        }
        var index = InputChannelChoices.IndexOf((IReadOnlyList<InputChannelChoice>)_guideChannels.ItemsSource, state.Settings);
        if (_guideChannels.SelectedIndex != index) { _guideChannels.SelectedIndex = index; }
        _guideChannels.IsEnabled = ready;
    }

    /// <summary>The input's name; "Windows default" names the device it stands for.</summary>
    private string GuideMicName()
    {
        if (CaptureDevice.SelectedItem is not DeviceChoice choice) { return "Not chosen"; }
        if (choice.Id is not null) { return choice.Name; }
        var standsFor = _devices.Devices.FirstOrDefault(d => d.Flow == DataFlow.Capture && d.IsDefault)?.Name;
        return standsFor is null ? choice.Name : $"{standsFor} (Windows default)";
    }
}
